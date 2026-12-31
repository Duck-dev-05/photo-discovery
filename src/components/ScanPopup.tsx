import { useEffect, useMemo, useState } from "react";
import { formatBytes, isDriveRoot, isScanActive } from "../api/tauri";
import type {
  ActiveScanContext,
  LocalDrive,
  ManualScanMode,
  NavSection,
  ScanLogEntry,
  ScanMode,
  ScanRoot,
  ScanSetupMode,
  ScanStatusSnapshot,
  ScanVisualState,
} from "../types";
import {
  AlertTriangleIcon,
  CheckCircleIcon,
  CloseIcon,
  FoldersIcon,
  HardDriveIcon,
  InfoIcon,
  PauseIcon,
  PhotoLibraryIcon,
  PlayIcon,
  RefreshIcon,
  ShieldCheckIcon,
  StopIcon,
  XCircleIcon,
} from "./Icons";
import {
  Button,
  Dialog,
  EmptyState,
  NoticeBanner,
  ProgressBar,
  StatusBadge,
  type BadgeTone,
} from "./ui";
import "./scan-popup.css";

export interface ScanPopupProps {
  open: boolean;
  onClose: () => void;
  scanRoots: ScanRoot[];
  localDrives: LocalDrive[];
  scanStatus: ScanStatusSnapshot;
  scanLogs: ScanLogEntry[];
  activeScanContext: ActiveScanContext | null;
  setupMode: ScanSetupMode;
  onChangeSetupMode: (mode: ScanSetupMode) => void;
  isStartingScan: boolean;
  isCancelling: boolean;
  rootError: string | null;
  onDismissError: () => void;
  onAddFolder: () => void;
  onToggleRoot: (id: number, enabled: boolean) => void;
  onRemoveRoot: (id: number) => void;
  onStartScan: (rootIds?: number[], scanMode?: ManualScanMode) => void;
  onScanDrives: (drives: LocalDrive[], scanMode?: ManualScanMode) => void;
  onRefreshDrives: () => void;
  onPauseScan: () => void;
  onResumeScan: () => void;
  onCancelScan: () => void;
  showDetailedPaths: boolean;
  confirmBeforeCancel?: boolean;
  onNavigate: (section: NavSection) => void;
}

export function formatElapsedTime(totalSec: number): string {
  const safeSec = Math.max(0, Math.floor(totalSec));
  const hrs = Math.floor(safeSec / 3600);
  const mins = Math.floor((safeSec % 3600) / 60);
  const secs = safeSec % 60;
  if (hrs > 0) {
    return `${hrs}:${String(mins).padStart(2, "0")}:${String(secs).padStart(2, "0")}`;
  }
  return `${String(mins).padStart(2, "0")}:${String(secs).padStart(2, "0")}`;
}

export function resolveScanProgressPercent(
  scanStatus: ScanStatusSnapshot,
): number | null {
  const { state, progressPercent } = scanStatus;
  if (state === "completed") return 100;
  if (
    typeof progressPercent === "number" &&
    Number.isFinite(progressPercent) &&
    progressPercent >= 0 &&
    progressPercent <= 100 &&
    (state === "preparing" || state === "scanning" || state === "paused")
  ) {
    return Math.round(progressPercent);
  }
  if (state === "preparing" || state === "scanning") {
    return null;
  }
  return 0;
}

export function inferScanContext(
  activeScanContext: ActiveScanContext | null,
  scanRoots: ScanRoot[],
): ActiveScanContext {
  if (activeScanContext && activeScanContext.locations.length > 0) {
    return activeScanContext;
  }
  const enabled = scanRoots.filter((r) => r.enabled);
  const source = enabled.length > 0 ? enabled : scanRoots;
  const hasDrive = source.some(isDriveRoot);
  return {
    scanType: hasDrive && source.every(isDriveRoot) ? "drive" : "folder",
    locations: source.map((r) => r.label || r.path),
  };
}

function getTone(
  state: ScanVisualState,
  isCancelling: boolean,
  hasWarnings: boolean,
): BadgeTone {
  if (isCancelling) return "warning";
  switch (state) {
    case "preparing":
    case "scanning":
      return "accent";
    case "paused":
    case "interrupted":
      return "warning";
    case "completed":
      return hasWarnings ? "warning" : "success";
    case "failed":
      return "danger";
    default:
      return "neutral";
  }
}

function getStatusBadgeLabel(
  state: ScanVisualState,
  isCancelling: boolean,
  hasWarnings: boolean,
): string {
  if (isCancelling) return "Stopping scan";
  switch (state) {
    case "preparing":
      return "Preparing";
    case "scanning":
      return "Scanning";
    case "paused":
      return "Paused";
    case "completed":
      return hasWarnings ? "Completed with warnings" : "Completed";
    case "interrupted":
      return "Stopped early";
    case "failed":
      return "Failed";
    default:
      return "Ready";
  }
}

function getScanModeLabel(scanMode: ScanMode): string {
  switch (scanMode) {
    case "initial":
      return "Initial scan";
    case "deep":
      return "Deep scan";
    case "quick":
      return "Quick scan";
    default:
      return "Quick update";
  }
}

function getStatusSummary(
  state: ScanVisualState,
  scanMode: ScanMode,
  isCancelling: boolean,
  hasWarnings: boolean,
  hasDisconnectedDrive: boolean,
  scanStatus: ScanStatusSnapshot,
): string {
  if (isCancelling) {
    return "Finishing current batch and stopping the scan. Already indexed photos will remain in your library.";
  }
  switch (state) {
    case "preparing":
      return scanMode === "deep"
        ? "Preparing deep content and metadata verification..."
        : scanMode === "incremental" || scanMode === "quick"
          ? "Checking selected locations for new or updated photos..."
          : "Checking selected locations and folder permissions...";
    case "scanning":
      return scanMode === "deep"
        ? "Re-verifying file hashes, metadata, and catalog consistency in read-only mode."
        : scanMode === "incremental" || scanMode === "quick"
          ? "Checking for new, updated, or moved photos in the background."
          : "Discovering and indexing photos in read-only mode.";
    case "paused":
      return "Scan is paused. Resume whenever you are ready, or close this popup to continue later.";
    case "completed":
      if (hasDisconnectedDrive) {
        return "Scan finished, but one or more drives were unavailable. Their previously indexed photos were preserved.";
      }
      if (hasWarnings) {
        return `Finished with warnings: ${scanStatus.imagesInserted.toLocaleString()} new, ${scanStatus.imagesUpdated.toLocaleString()} updated${scanStatus.imagesMissing > 0 ? `, ${scanStatus.imagesMissing.toLocaleString()} missing` : ""}. Some folders could not be accessed.`;
      }
      if (scanMode === "deep") {
        const verified = (scanStatus.filesVerified ?? 0).toLocaleString();
        const rehashed = (scanStatus.filesRehashed ?? 0).toLocaleString();
        return `Deep verification finished: ${verified} verified (${rehashed} rehashed), ${scanStatus.imagesInserted.toLocaleString()} new, ${scanStatus.imagesUpdated.toLocaleString()} updated${scanStatus.imagesMissing > 0 ? `, ${scanStatus.imagesMissing.toLocaleString()} missing` : ""}.`;
      }
      return `Finished: ${scanStatus.imagesInserted.toLocaleString()} new, ${scanStatus.imagesUpdated.toLocaleString()} updated${scanStatus.imagesMissing > 0 ? `, ${scanStatus.imagesMissing.toLocaleString()} missing` : ""}.`;
    case "interrupted":
      return "The scan was stopped before finishing. Photos already indexed remain safely in your library.";
    case "failed":
      return (
        scanStatus.error ||
        "One or more locations could not be scanned. Previously discovered photos are preserved."
      );
    default:
      return "Choose folders or local drives to search for photos.";
  }
}

export function ScanPopup({
  open,
  onClose,
  scanRoots,
  localDrives,
  scanStatus,
  scanLogs,
  activeScanContext,
  setupMode,
  onChangeSetupMode,
  isStartingScan,
  isCancelling,
  rootError,
  onDismissError,
  onAddFolder,
  onToggleRoot,
  onRemoveRoot,
  onStartScan,
  onScanDrives,
  onRefreshDrives,
  onPauseScan,
  onResumeScan,
  onCancelScan,
  showDetailedPaths,
  confirmBeforeCancel = true,
  onNavigate,
}: ScanPopupProps) {
  const [viewMode, setViewMode] = useState<"status" | "setup">("setup");
  const [logsExpanded, setLogsExpanded] = useState(false);
  const [logFilter, setLogFilter] = useState<"all" | "warning" | "error">("all");
  const [confirmRemove, setConfirmRemove] = useState<ScanRoot | null>(null);
  const [cancelDialogOpen, setCancelDialogOpen] = useState(false);
  const [selectedDrivePaths, setSelectedDrivePaths] = useState<string[]>([]);
  const [selectedScanMode, setSelectedScanMode] = useState<ManualScanMode>("quick");

  const { state: scanState, elapsedSec } = scanStatus;
  const isActive = isScanActive(scanState);
  const hasSessionData = scanState !== "not-started" || isStartingScan;

  // Automatically show live status when a scan is running, just started, or finished with warnings/errors
  useEffect(() => {
    if (!open) return;
    if (
      isActive ||
      isStartingScan ||
      scanState === "failed" ||
      (scanState === "completed" &&
        (scanStatus.errorCount > 0 ||
          scanStatus.directoriesSkipped > 0 ||
          scanLogs.some((l) => l.severity === "warning" || l.severity === "error")))
    ) {
      setViewMode("status");
    } else if (scanState === "not-started") {
      setViewMode("setup");
    }
  }, [
    open,
    isActive,
    isStartingScan,
    scanState,
    scanStatus.errorCount,
    scanStatus.directoriesSkipped,
    scanLogs,
  ]);

  // Dismiss on Escape when no child confirmation dialog is open
  useEffect(() => {
    if (!open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !cancelDialogOpen && !confirmRemove) {
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [open, onClose, cancelDialogOpen, confirmRemove]);

  const enabledRoots = useMemo(
    () => scanRoots.filter((t) => t.enabled),
    [scanRoots],
  );
  const availableDrives = useMemo(
    () => localDrives.filter((d) => d.available),
    [localDrives],
  );
  const selectedDrives = useMemo(
    () =>
      localDrives.filter(
        (d) => d.available && selectedDrivePaths.includes(d.path),
      ),
    [localDrives, selectedDrivePaths],
  );
  const unavailableRoots = useMemo(
    () => scanRoots.filter((r) => r.enabled && !r.available),
    [scanRoots],
  );

  const displayLogs = useMemo(() => {
    const entries = [...scanLogs];
    if (
      scanStatus.error &&
      !entries.some(
        (l) => l.severity === "error" && l.detail === scanStatus.error,
      )
    ) {
      entries.unshift({
        id: `status-error-${scanStatus.sessionId ?? "latest"}`,
        severity: "error",
        title: "Scan error",
        detail: scanStatus.error,
      });
    }
    if (
      scanStatus.directoriesSkipped > 0 &&
      !entries.some((l) => l.severity === "warning" || l.severity === "error")
    ) {
      entries.unshift({
        id: `skipped-summary-${scanStatus.sessionId ?? "latest"}`,
        severity: "warning",
        title: `Skipped ${scanStatus.directoriesSkipped.toLocaleString()} folder${scanStatus.directoriesSkipped === 1 ? "" : "s"}`,
        detail:
          "Excluded system folders (such as $RECYCLE.BIN or System Volume Information), symlinks/junctions, or custom exclusions were skipped.",
      });
    }
    return entries;
  }, [scanLogs, scanStatus.error, scanStatus.directoriesSkipped, scanStatus.sessionId]);

  const warningCount = useMemo(
    () => displayLogs.filter((l) => l.severity === "warning").length,
    [displayLogs],
  );
  const errorCount = useMemo(
    () => displayLogs.filter((l) => l.severity === "error").length,
    [displayLogs],
  );
  const totalIssues = Math.max(scanStatus.errorCount, warningCount + errorCount);
  const hasWarnings = totalIssues > 0 || scanStatus.directoriesSkipped > 0;
  const hasDisconnectedDrive =
    unavailableRoots.length > 0 ||
    displayLogs.some((l) => l.title.toLowerCase().includes("unavailable"));

  // Automatically expand the issues drawer whenever warnings or errors are present
  useEffect(() => {
    if (!open) return;
    if (hasWarnings || errorCount > 0 || scanState === "failed") {
      setLogsExpanded(true);
    }
  }, [open, hasWarnings, errorCount, scanState]);

  const filteredLogs = useMemo(
    () =>
      displayLogs.filter((l) =>
        logFilter === "all" ? true : l.severity === logFilter,
      ),
    [displayLogs, logFilter],
  );

  const context = useMemo(
    () => inferScanContext(activeScanContext, scanRoots),
    [activeScanContext, scanRoots],
  );

  const progressBarValue = resolveScanProgressPercent(scanStatus);
  const isDeterminate =
    progressBarValue !== null &&
    (scanState === "preparing" ||
      scanState === "scanning" ||
      scanState === "paused" ||
      scanState === "completed");

  const formattedTime = formatElapsedTime(elapsedSec);

  const toggleDriveSelection = (drivePath: string) => {
    setSelectedDrivePaths((prev) =>
      prev.includes(drivePath)
        ? prev.filter((p) => p !== drivePath)
        : [...prev, drivePath],
    );
  };

  const handleSelectAllDrives = () => {
    setSelectedDrivePaths(availableDrives.map((d) => d.path));
  };

  const handleRequestCancel = () => {
    if (isCancelling) return;
    if (confirmBeforeCancel) {
      setCancelDialogOpen(true);
    } else {
      onCancelScan();
    }
  };

  const canStart =
    !isActive &&
    !isStartingScan &&
    (setupMode === "folders"
      ? enabledRoots.length > 0
      : selectedDrives.length > 0);

  const handlePrimaryStart = () => {
    if (!canStart) return;
    setViewMode("status");
    if (setupMode === "folders") {
      onStartScan(
        enabledRoots.map((r) => r.id),
        selectedScanMode,
      );
    } else {
      onScanDrives(selectedDrives, selectedScanMode);
    }
  };

  if (!open) return null;

  const locationSummary =
    context.locations.length === 0
      ? "Enabled locations"
      : context.locations.length <= 2
        ? context.locations.join(", ")
        : `${context.locations.slice(0, 2).join(", ")} +${context.locations.length - 2} more`;

  return (
    <>
      <div
        className="dialog-backdrop scan-popup-backdrop"
        role="presentation"
        onClick={(event) => {
          if (event.target === event.currentTarget) {
            onClose();
          }
        }}
      >
        <div
          className="scan-popup-panel"
          role="dialog"
          aria-modal="true"
          aria-labelledby="scan-popup-title"
        >
          {/* Header */}
          <div className="scan-popup-header">
            <div className="scan-popup-title-group">
              <div className="scan-popup-title-row">
                <h2 id="scan-popup-title">
                  {viewMode === "status" && hasSessionData
                    ? context.scanType === "drive"
                      ? "Full Drive Scan"
                      : "Folder Scan"
                    : "Scan for Photos"}
                </h2>
                <StatusBadge
                  tone={getTone(scanState, isCancelling, hasWarnings)}
                  dot
                >
                  {getStatusBadgeLabel(scanState, isCancelling, hasWarnings)}
                </StatusBadge>
              </div>
              <p className="scan-popup-subtitle">
                {viewMode === "status" && hasSessionData
                  ? locationSummary
                  : "Find photos in folders or across entire drives. Original files are never modified."}
              </p>
            </div>

            <div className="scan-popup-header-right">
              {hasSessionData && !isActive && (
                <div
                  className="scan-popup-view-switch"
                  role="tablist"
                  aria-label="Scan dialog view"
                >
                  <button
                    type="button"
                    role="tab"
                    aria-selected={viewMode === "status"}
                    className={viewMode === "status" ? "is-active" : ""}
                    onClick={() => setViewMode("status")}
                  >
                    Last Scan
                  </button>
                  <button
                    type="button"
                    role="tab"
                    aria-selected={viewMode === "setup"}
                    className={viewMode === "setup" ? "is-active" : ""}
                    onClick={() => setViewMode("setup")}
                  >
                    New Scan
                  </button>
                </div>
              )}

              <button
                type="button"
                className="dialog-close"
                onClick={onClose}
                aria-label="Close scan popup"
                title={
                  isActive
                    ? "Close popup (scan continues in background)"
                    : "Close"
                }
              >
                <CloseIcon size={16} />
              </button>
            </div>
          </div>

          {/* Body */}
          <div className="scan-popup-body">
            {rootError && (
              <NoticeBanner
                tone="danger"
                title="Could not complete action"
                message={rootError}
                onDismiss={onDismissError}
              />
            )}

            {hasDisconnectedDrive && viewMode === "status" && (
              <NoticeBanner
                tone="warning"
                title="Drive unavailable"
                message="One or more selected drives are currently disconnected. Already indexed photos from those locations have been preserved."
              />
            )}

            {viewMode === "status" && hasSessionData ? (
              <div className="scan-popup-status">
                {/* Overview Metadata Strip */}
                <div className="scan-popup-meta-row">
                  <div className="scan-popup-meta-chip">
                    {context.scanType === "drive" ? (
                      <HardDriveIcon size={13} />
                    ) : (
                      <FoldersIcon size={13} />
                    )}
                    <span>
                      {context.scanType === "drive"
                        ? "Full Drive Scan"
                        : "Folder Scan"}
                    </span>
                  </div>
                  <div className="scan-popup-meta-chip" title={context.locations.join(", ")}>
                    <span className="scan-popup-meta-loc">{locationSummary}</span>
                  </div>
                  <div className="scan-popup-meta-chip scan-popup-meta-time">
                    Elapsed {formattedTime}
                  </div>
                </div>

                {/* Progress Section */}
                <div className="scan-popup-progress-card">
                  <div className="scan-popup-progress-head">
                    <span className="scan-popup-progress-activity">
                      {isCancelling
                        ? "Stopping scan..."
                        : scanState === "preparing"
                          ? "Preparing scan..."
                          : scanState === "scanning"
                            ? isDeterminate
                              ? `Scanning photos (${progressBarValue}%)`
                              : "Scanning files and folders..."
                            : scanState === "paused"
                              ? "Scan paused"
                              : scanState === "completed"
                                ? hasWarnings
                                  ? "Completed with warnings"
                                  : "Scan complete"
                                : scanState === "interrupted"
                                  ? "Stopped by user"
                                  : "Scan failed"}
                    </span>
                    <span className="scan-popup-progress-right">
                      {isDeterminate && progressBarValue !== null
                        ? `${progressBarValue}%`
                        : isActive
                          ? `${scanStatus.itemsInspected.toLocaleString()} items checked`
                          : formattedTime}
                    </span>
                  </div>

                  <ProgressBar
                    value={progressBarValue}
                    tone={getTone(scanState, isCancelling, hasWarnings)}
                    label="Scan progress"
                  />

                  <p className="scan-popup-status-copy">
                    {getStatusSummary(
                      scanState,
                      scanStatus.scanMode,
                      isCancelling,
                      hasWarnings,
                      hasDisconnectedDrive,
                      scanStatus,
                    )}
                  </p>

                  {showDetailedPaths && scanStatus.currentPath && isActive && (
                    <div
                      className="scan-popup-current-path"
                      title={scanStatus.currentPath}
                    >
                      Checking: {scanStatus.currentPath}
                    </div>
                  )}
                </div>

                {/* Aggregated Live Metrics */}
                <div className="scan-popup-metrics">
                  <div className="scan-popup-metric">
                    <span className="scan-popup-metric-label">
                      Items Checked
                    </span>
                    <strong className="scan-popup-metric-value">
                      {scanStatus.itemsInspected.toLocaleString()}
                    </strong>
                    <span className="scan-popup-metric-sub">
                      {scanStatus.foldersVisited.toLocaleString()}{" "}
                      {scanStatus.foldersVisited === 1 ? "folder" : "folders"}
                    </span>
                  </div>

                  <div className="scan-popup-metric">
                    <span className="scan-popup-metric-label">
                      {scanStatus.scanMode === "deep"
                        ? "Files Verified"
                        : "Images Indexed"}
                    </span>
                    <strong className="scan-popup-metric-value">
                      {scanStatus.scanMode === "deep"
                        ? (scanStatus.filesVerified ?? scanStatus.photosIndexed).toLocaleString()
                        : scanStatus.photosIndexed.toLocaleString()}
                    </strong>
                    <span className="scan-popup-metric-sub">
                      {scanStatus.scanMode === "deep"
                        ? `${(scanStatus.filesRehashed ?? 0).toLocaleString()} rehashed · ${(scanStatus.metadataUpdated ?? 0).toLocaleString()} metadata`
                        : `${scanStatus.imagesInserted.toLocaleString()} new · ${scanStatus.imagesUpdated.toLocaleString()} updated${(scanStatus.unchangedSkipped ?? 0) > 0 ? ` · ${(scanStatus.unchangedSkipped ?? 0).toLocaleString()} skipped` : ""}`}
                    </span>
                  </div>

                  <div className="scan-popup-metric">
                    <span className="scan-popup-metric-label">
                      {scanStatus.scanMode === "deep"
                        ? "Reconciliation"
                        : "Skipped / Issues"}
                    </span>
                    <strong className="scan-popup-metric-value">
                      {scanStatus.scanMode === "deep"
                        ? (scanStatus.reconciliationState ?? "pending").replace(/^[a-z]/, (c) => c.toUpperCase())
                        : scanStatus.directoriesSkipped.toLocaleString()}
                    </strong>
                    <span className="scan-popup-metric-sub">
                      {scanStatus.scanMode === "deep"
                        ? `${scanStatus.imagesMissing.toLocaleString()} missing · ${totalIssues > 0 ? `${totalIssues.toLocaleString()} ${totalIssues === 1 ? "issue" : "issues"}` : "No issues"}`
                        : totalIssues > 0
                          ? `${totalIssues.toLocaleString()} ${totalIssues === 1 ? "issue" : "issues"}`
                          : "No access issues"}
                    </span>
                  </div>

                  <div className="scan-popup-metric">
                    <span className="scan-popup-metric-label">
                      Elapsed Time
                    </span>
                    <strong className="scan-popup-metric-value">
                      {formattedTime}
                    </strong>
                    <span className="scan-popup-metric-sub">
                      {getScanModeLabel(scanStatus.scanMode)}
                    </span>
                  </div>
                </div>

                {/* Collapsible Activity & Issues Drawer */}
                <div className="scan-popup-logs-box">
                  <button
                    type="button"
                    className="scan-popup-logs-toggle"
                    aria-expanded={logsExpanded}
                    onClick={() => setLogsExpanded((prev) => !prev)}
                  >
                    <span>
                      Activity &amp; Issues
                      {displayLogs.length > 0 ? ` (${displayLogs.length})` : ""}
                      {warningCount > 0
                        ? ` · ${warningCount} ${warningCount === 1 ? "warning" : "warnings"}`
                        : ""}
                      {errorCount > 0
                        ? ` · ${errorCount} ${errorCount === 1 ? "error" : "errors"}`
                        : ""}
                    </span>
                    <span className="scan-popup-logs-chevron">
                      {logsExpanded ? "Hide" : "Show"}
                    </span>
                  </button>

                  {logsExpanded && (
                    <div className="scan-popup-logs-content">
                      <div className="scan-popup-log-filters">
                        {(["all", "warning", "error"] as const).map((f) => (
                          <button
                            key={f}
                            type="button"
                            className={logFilter === f ? "is-active" : ""}
                            onClick={() => setLogFilter(f)}
                          >
                            {f === "all"
                              ? "All"
                              : f === "warning"
                                ? `Warnings${warningCount > 0 ? ` (${warningCount})` : ""}`
                                : `Errors${errorCount > 0 ? ` (${errorCount})` : ""}`}
                          </button>
                        ))}
                      </div>

                      {filteredLogs.length === 0 ? (
                        <div className="scan-popup-log-empty">
                          <CheckCircleIcon size={15} />
                          <span>
                            {displayLogs.length === 0
                              ? "No skipped folders, warnings, or errors reported."
                              : "No entries match this filter."}
                          </span>
                        </div>
                      ) : (
                        <div className="scan-popup-log-list">
                          {filteredLogs.map((entry) => (
                            <div
                              key={entry.id}
                              className={`scan-popup-log-item scan-popup-log-item--${entry.severity}`}
                            >
                              <span className="scan-popup-log-icon">
                                {entry.severity === "error" ? (
                                  <XCircleIcon size={14} />
                                ) : entry.severity === "warning" ? (
                                  <AlertTriangleIcon size={14} />
                                ) : (
                                  <InfoIcon size={14} />
                                )}
                              </span>
                              <div className="scan-popup-log-body">
                                <span className="scan-popup-log-title">
                                  {entry.title}
                                </span>
                                <span className="scan-popup-log-detail">
                                  {entry.detail}
                                </span>
                                {entry.path && (
                                  <span className="scan-popup-log-path">
                                    {entry.path}
                                  </span>
                                )}
                              </div>
                            </div>
                          ))}
                        </div>
                      )}
                    </div>
                  )}
                </div>
              </div>
            ) : (
              /* Setup Mode: Choose Folder Scan or Full Drive Scan */
              <div className="scan-popup-setup">
                <div
                  className="scan-popup-mode-grid"
                  role="radiogroup"
                  aria-label="Scan type"
                >
                  <button
                    type="button"
                    role="radio"
                    aria-checked={setupMode === "folders"}
                    disabled={isActive}
                    className={`scan-popup-mode-card${setupMode === "folders" ? " is-selected" : ""}`}
                    onClick={() => onChangeSetupMode("folders")}
                  >
                    <span className="scan-popup-mode-icon" aria-hidden="true">
                      <FoldersIcon size={17} />
                    </span>
                    <span className="scan-popup-mode-copy">
                      <strong>Folder Scan</strong>
                      <span>
                        Scan specific folders and all subfolders inside them.
                      </span>
                    </span>
                  </button>

                  <button
                    type="button"
                    role="radio"
                    aria-checked={setupMode === "drives"}
                    disabled={isActive}
                    className={`scan-popup-mode-card${setupMode === "drives" ? " is-selected" : ""}`}
                    onClick={() => onChangeSetupMode("drives")}
                  >
                    <span className="scan-popup-mode-icon" aria-hidden="true">
                      <HardDriveIcon size={17} />
                    </span>
                    <span className="scan-popup-mode-copy">
                      <strong>Full Drive Scan</strong>
                      <span>
                        Search entire local drives. System folders are skipped.
                      </span>
                    </span>
                  </button>
                </div>

                <div
                  className="scan-popup-depth-row"
                  role="radiogroup"
                  aria-label="Verification mode"
                >
                  <button
                    type="button"
                    role="radio"
                    aria-checked={selectedScanMode === "quick"}
                    disabled={isActive}
                    className={`scan-popup-depth-pill${selectedScanMode === "quick" ? " is-selected" : ""}`}
                    onClick={() => setSelectedScanMode("quick")}
                  >
                    <strong>Quick Scan</strong>
                    <span>Fast check for new and modified photos</span>
                  </button>
                  <button
                    type="button"
                    role="radio"
                    aria-checked={selectedScanMode === "deep"}
                    disabled={isActive}
                    className={`scan-popup-depth-pill${selectedScanMode === "deep" ? " is-selected" : ""}`}
                    onClick={() => setSelectedScanMode("deep")}
                  >
                    <strong>Deep Scan</strong>
                    <span>Re-hash files, verify metadata &amp; reconcile</span>
                  </button>
                </div>

                {setupMode === "folders" ? (
                  <div className="scan-popup-scope">
                    <div className="scan-popup-scope-bar">
                      <span>
                        {scanRoots.length === 0
                          ? "No folders added yet"
                          : `${enabledRoots.length} of ${scanRoots.length} ${scanRoots.length === 1 ? "folder" : "folders"} selected`}
                      </span>
                      <Button
                        size="sm"
                        variant="secondary"
                        disabled={isActive}
                        onClick={onAddFolder}
                      >
                        + Choose Folder
                      </Button>
                    </div>

                    {scanRoots.length === 0 ? (
                      <EmptyState
                        compact
                        icon={<FoldersIcon size={18} />}
                        title="Choose a folder to scan"
                        description="Select a folder such as Pictures or Desktop. Photo Discovery reads files without modifying them."
                        actions={
                          <Button
                            variant="secondary"
                            size="sm"
                            onClick={onAddFolder}
                          >
                            + Choose Folder
                          </Button>
                        }
                      />
                    ) : (
                      <ul className="scan-popup-targets">
                        {scanRoots.map((t) => (
                          <li key={t.id} className="scan-popup-target-row">
                            <label className="scan-popup-target-check">
                              <input
                                type="checkbox"
                                checked={t.enabled}
                                disabled={isActive}
                                onChange={() => onToggleRoot(t.id, !t.enabled)}
                              />
                              <FoldersIcon size={15} />
                              <div className="scan-popup-target-copy">
                                <strong>{t.label}</strong>
                                <code title={t.path}>{t.path}</code>
                              </div>
                            </label>
                            <div className="scan-popup-target-meta">
                              <span>{t.photoCount.toLocaleString()} photos</span>
                              <span
                                className={
                                  !t.available ? "scan-popup-text-warn" : undefined
                                }
                              >
                                {t.available
                                  ? formatBytes(t.totalBytes)
                                  : "Unavailable"}
                              </span>
                            </div>
                            <Button
                              size="sm"
                              variant="subtle"
                              disabled={isActive}
                              onClick={() => setConfirmRemove(t)}
                            >
                              Remove
                            </Button>
                          </li>
                        ))}
                      </ul>
                    )}
                  </div>
                ) : (
                  <div className="scan-popup-scope">
                    <div className="scan-popup-scope-bar">
                      <span>
                        {localDrives.length === 0
                          ? "No local drives detected"
                          : `${selectedDrives.length} of ${availableDrives.length} available ${availableDrives.length === 1 ? "drive" : "drives"} selected`}
                      </span>
                      <div className="scan-popup-scope-actions">
                        <Button
                          size="sm"
                          variant="subtle"
                          disabled={isActive || availableDrives.length === 0}
                          onClick={
                            selectedDrives.length === availableDrives.length
                              ? () => setSelectedDrivePaths([])
                              : handleSelectAllDrives
                          }
                        >
                          {selectedDrives.length === availableDrives.length &&
                          availableDrives.length > 0
                            ? "Clear"
                            : "Select All"}
                        </Button>
                        <Button
                          size="sm"
                          variant="secondary"
                          disabled={isActive}
                          leadingIcon={<RefreshIcon size={12} />}
                          onClick={onRefreshDrives}
                        >
                          Refresh
                        </Button>
                      </div>
                    </div>

                    {localDrives.length === 0 ? (
                      <EmptyState
                        compact
                        icon={<HardDriveIcon size={18} />}
                        title="No drives found"
                        description="Connect a drive and click Refresh, or switch to Folder Scan."
                      />
                    ) : (
                      <ul className="scan-popup-targets">
                        {localDrives.map((drive) => {
                          const checked = selectedDrivePaths.includes(
                            drive.path,
                          );
                          const existingRoot = scanRoots.find(
                            (r) =>
                              r.path.toLowerCase() === drive.path.toLowerCase(),
                          );
                          return (
                            <li
                              key={drive.path}
                              className="scan-popup-target-row"
                            >
                              <label className="scan-popup-target-check">
                                <input
                                  type="checkbox"
                                  checked={checked}
                                  disabled={isActive || !drive.available}
                                  onChange={() =>
                                    toggleDriveSelection(drive.path)
                                  }
                                />
                                <HardDriveIcon size={15} />
                                <div className="scan-popup-target-copy">
                                  <strong>{drive.label}</strong>
                                  <code>{drive.path}</code>
                                </div>
                              </label>
                              <div className="scan-popup-target-meta">
                                <span>
                                  {existingRoot
                                    ? `${existingRoot.photoCount.toLocaleString()} photos`
                                    : "Not scanned yet"}
                                </span>
                                <span
                                  className={
                                    !drive.available
                                      ? "scan-popup-text-warn"
                                      : undefined
                                  }
                                >
                                  {drive.available ? "Available" : "Unavailable"}
                                </span>
                              </div>
                              <span />
                            </li>
                          );
                        })}
                      </ul>
                    )}
                  </div>
                )}
              </div>
            )}
          </div>

          {/* Footer */}
          <div className="scan-popup-footer">
            <div className="scan-popup-footer-hint">
              <ShieldCheckIcon size={13} />
              <span>
                {isActive
                  ? "Closing this popup keeps the scan running in the background."
                  : "Read-only scan: original photos are never changed or deleted."}
              </span>
            </div>

            <div className="scan-popup-footer-actions">
              {viewMode === "status" && hasSessionData ? (
                <>
                  {(scanState === "preparing" || scanState === "scanning") && (
                    <>
                      <Button
                        size="sm"
                        variant="secondary"
                        leadingIcon={<PauseIcon size={13} />}
                        disabled={isCancelling}
                        onClick={onPauseScan}
                      >
                        Pause
                      </Button>
                      <Button
                        size="sm"
                        variant="danger"
                        leadingIcon={<StopIcon size={13} />}
                        disabled={isCancelling}
                        onClick={handleRequestCancel}
                      >
                        {isCancelling ? "Stopping..." : "Cancel Scan"}
                      </Button>
                      <Button size="sm" variant="primary" onClick={onClose}>
                        Run in Background
                      </Button>
                    </>
                  )}

                  {scanState === "paused" && (
                    <>
                      <Button
                        size="sm"
                        variant="primary"
                        leadingIcon={<PlayIcon size={13} />}
                        disabled={isCancelling}
                        onClick={onResumeScan}
                      >
                        Resume
                      </Button>
                      <Button
                        size="sm"
                        variant="danger"
                        leadingIcon={<StopIcon size={13} />}
                        disabled={isCancelling}
                        onClick={handleRequestCancel}
                      >
                        {isCancelling ? "Stopping..." : "Cancel Scan"}
                      </Button>
                      <Button size="sm" variant="secondary" onClick={onClose}>
                        Close
                      </Button>
                    </>
                  )}

                  {!isActive && (
                    <>
                      <Button
                        size="sm"
                        variant="secondary"
                        onClick={() => setViewMode("setup")}
                      >
                        {scanState === "failed" ? "Retry / Configure" : "New Scan"}
                      </Button>
                      <Button
                        size="sm"
                        variant="primary"
                        leadingIcon={<PhotoLibraryIcon size={13} />}
                        onClick={() => {
                          onClose();
                          onNavigate("library");
                        }}
                      >
                        View Photos
                      </Button>
                    </>
                  )}
                </>
              ) : (
                <>
                  <Button size="sm" variant="secondary" onClick={onClose}>
                    Close
                  </Button>
                  <Button
                    size="sm"
                    variant="primary"
                    leadingIcon={<PlayIcon size={13} />}
                    disabled={!canStart}
                    onClick={handlePrimaryStart}
                  >
                    {isStartingScan
                      ? "Starting..."
                      : setupMode === "drives"
                        ? selectedDrives.length > 1
                          ? `Scan ${selectedDrives.length} Drives`
                          : "Start Drive Scan"
                        : enabledRoots.length > 1
                          ? `Scan ${enabledRoots.length} Folders`
                          : "Start Folder Scan"}
                  </Button>
                </>
              )}
            </div>
          </div>
        </div>
      </div>

      {/* Cancel Scan Confirmation Dialog */}
      <Dialog
        open={cancelDialogOpen}
        title="Stop this scan?"
        description="The current scan will stop now. Any photos already indexed will remain safely in your library, and your original files will not be affected."
        onClose={() => setCancelDialogOpen(false)}
        footer={
          <>
            <Button
              variant="secondary"
              size="sm"
              onClick={() => setCancelDialogOpen(false)}
            >
              Keep Scanning
            </Button>
            <Button
              variant="danger"
              size="sm"
              onClick={() => {
                setCancelDialogOpen(false);
                onCancelScan();
              }}
            >
              Stop Scan
            </Button>
          </>
        }
      />

      {/* Remove Root Confirmation Dialog */}
      <Dialog
        open={confirmRemove !== null}
        title="Remove folder from scan list?"
        description={
          confirmRemove
            ? `Remove "${confirmRemove.path}" from Photo Discovery? Its entries will be cleared from your library, while your original files on disk remain completely untouched.`
            : undefined
        }
        onClose={() => setConfirmRemove(null)}
        footer={
          <>
            <Button
              variant="secondary"
              size="sm"
              onClick={() => setConfirmRemove(null)}
            >
              Cancel
            </Button>
            <Button
              variant="danger"
              size="sm"
              onClick={() => {
                if (confirmRemove) {
                  onRemoveRoot(confirmRemove.id);
                }
                setConfirmRemove(null);
              }}
            >
              Remove Folder
            </Button>
          </>
        }
      />
    </>
  );
}
