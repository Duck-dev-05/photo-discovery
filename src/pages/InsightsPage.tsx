import { memo, useCallback, useEffect, useMemo, useState } from "react";
import {
  EMPTY_METADATA_INSIGHTS,
  formatAppError,
  formatBytes,
  getMetadataInsights,
} from "../api/tauri";
import type {
  LibraryMetadataFilter,
  MetadataInsightsResponse,
  NavSection,
} from "../types";
import {
  ArrowRightIcon,
  CameraIcon,
  CheckCircleIcon,
  PhotoLibraryIcon,
  RefreshIcon,
  ScanCenterIcon,
  SparklesIcon,
} from "../components/Icons";
import {
  Button,
  EmptyState,
  NoticeBanner,
  StatusBadge,
  Surface,
} from "../components/ui";
import "./insights.css";

export interface InsightsPageProps {
  isScanning?: boolean;
  refreshKey?: number;
  onOpenMetadataFilter: (filter: LibraryMetadataFilter) => void;
  onOpenLibraryFilter: (filter: string) => void;
  onStartDeepScan: (rootIds?: number[]) => void;
  onOpenScanPopup: () => void;
  onNavigate: (section: NavSection) => void;
}

type InsightsTab = "all" | "gear" | "workflow" | "health";

function percentOf(part: number, whole: number): number {
  if (whole <= 0 || part <= 0) return 0;
  return Math.min(100, Math.round((part / whole) * 100));
}

function InsightsPageInner({
  isScanning = false,
  refreshKey = 0,
  onOpenMetadataFilter,
  onOpenLibraryFilter,
  onStartDeepScan,
  onOpenScanPopup,
  onNavigate,
}: InsightsPageProps) {
  const [insights, setInsights] = useState<MetadataInsightsResponse>(
    EMPTY_METADATA_INSIGHTS,
  );
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [activeTab, setActiveTab] = useState<InsightsTab>("all");

  const loadInsights = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const data = await getMetadataInsights();
      setInsights(data);
    } catch (err) {
      setError(formatAppError(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadInsights();
  }, [loadInsights, refreshKey]);

  const maxCameraCount = useMemo(
    () => insights.cameras.reduce((m, c) => Math.max(m, c.count), 1),
    [insights.cameras],
  );

  const maxLensCount = useMemo(
    () => insights.lenses.reduce((m, l) => Math.max(m, l.count), 1),
    [insights.lenses],
  );

  const maxFormatBytes = useMemo(
    () => insights.formats.reduce((m, f) => Math.max(m, f.totalBytes), 1),
    [insights.formats],
  );

  const unverifiedCount =
    insights.health.partial +
    insights.health.failed +
    insights.health.notInspected;

  const originalPct = percentOf(
    insights.workflow.originalUnedited,
    insights.totalPhotos,
  );
  const editedPct = percentOf(
    insights.workflow.editedCount,
    insights.totalPhotos,
  );

  const showGear = activeTab === "all" || activeTab === "gear";
  const showWorkflow = activeTab === "all" || activeTab === "workflow";
  const showHealth = activeTab === "all" || activeTab === "health";

  return (
    <div className="ins-page">
      <header className="ins-header">
        <div>
          <div className="ins-title-row">
            <h1>Camera &amp; Gear Insights</h1>
            <StatusBadge tone="accent">Click any item to filter</StatusBadge>
          </div>
          <p>
            Browse your library by camera body, lens, editing workflow, native
            HDR dynamic range, format footprint, and metadata health.
          </p>
        </div>

        <div className="ins-header-actions">
          <Button
            variant="secondary"
            size="sm"
            leadingIcon={<RefreshIcon size={14} />}
            onClick={() => void loadInsights()}
            disabled={loading}
          >
            Refresh
          </Button>
          <Button
            variant="primary"
            size="sm"
            leadingIcon={<ScanCenterIcon size={14} />}
            disabled={isScanning}
            onClick={() =>
              onStartDeepScan(
                insights.rootsNeedingDeepScan.length > 0
                  ? insights.rootsNeedingDeepScan
                  : undefined,
              )
            }
          >
            {isScanning ? "Scan Running..." : "Run Deep Scan"}
          </Button>
        </div>
      </header>

      {error && (
        <NoticeBanner
          tone="danger"
          title="Could not load metadata insights"
          message={error}
          onDismiss={() => setError(null)}
        />
      )}

      {loading && insights.totalPhotos === 0 ? (
        <Surface padding="lg" className="ins-loading">
          <CameraIcon size={24} />
          <p>Aggregating camera, lens, and metadata insights...</p>
        </Surface>
      ) : insights.totalPhotos === 0 ? (
        <Surface padding="xl">
          <EmptyState
            icon={<CameraIcon size={28} />}
            title="No indexed photos yet"
            description="Scan a photo folder or drive to inspect camera bodies, lenses, editing software, Native HDR images, and format storage breakdowns."
            actions={
              <>
                <Button
                  variant="primary"
                  leadingIcon={<ScanCenterIcon size={15} />}
                  onClick={onOpenScanPopup}
                >
                  Scan Photos
                </Button>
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
        <>
          {/* Compact Single-Strip Summary + Section Tabs */}
          <Surface padding="sm" className="ins-summary-strip" aria-label="Insights summary">
            <div className="ins-summary-metrics">
              <div className="ins-metric">
                <span className="ins-metric-label">Photos</span>
                <strong className="ins-metric-value">
                  {insights.totalPhotos.toLocaleString()}
                </strong>
                <span className="ins-metric-sub">
                  ({formatBytes(insights.totalBytes)})
                </span>
              </div>
              <span className="ins-metric-sep" aria-hidden="true" />
              <div className="ins-metric">
                <span className="ins-metric-label">Cameras</span>
                <strong className="ins-metric-value">
                  {insights.cameras.length.toLocaleString()}
                </strong>
              </div>
              <span className="ins-metric-sep" aria-hidden="true" />
              <div className="ins-metric">
                <span className="ins-metric-label">Lenses</span>
                <strong className="ins-metric-value">
                  {insights.lenses.length.toLocaleString()}
                </strong>
              </div>
              <span className="ins-metric-sep" aria-hidden="true" />
              <div className="ins-metric">
                <span className="ins-metric-label">Native HDR</span>
                <strong className="ins-metric-value">
                  {insights.hdr.nativeHdr.toLocaleString()}
                </strong>
              </div>
            </div>

            <div className="ins-tab-bar" role="tablist" aria-label="Insights sections">
              {(
                [
                  { id: "all", label: "All" },
                  { id: "gear", label: "Cameras & Lenses" },
                  { id: "workflow", label: "Workflow & HDR" },
                  { id: "health", label: "Health & Formats" },
                ] as const
              ).map((tab) => (
                <button
                  key={tab.id}
                  type="button"
                  role="tab"
                  aria-selected={activeTab === tab.id}
                  className={`ins-tab-pill${activeTab === tab.id ? " is-active" : ""}`}
                  onClick={() => setActiveTab(tab.id)}
                >
                  {tab.label}
                </button>
              ))}
            </div>
          </Surface>

          {/* Cameras & Lenses Row */}
          {showGear && (
            <div className="ins-two-col">
              {/* Camera Bodies */}
              <Surface padding="md" className="ins-card" aria-label="Camera body breakdown">
                <div className="ins-card-head">
                  <div>
                    <h2>Camera Bodies</h2>
                    <p>Click a camera to filter your Photo Library.</p>
                  </div>
                  <StatusBadge tone="neutral">
                    {insights.cameras.length} detected
                  </StatusBadge>
                </div>

                {insights.cameras.length === 0 ? (
                  <div className="ins-empty-inline">
                    No camera model metadata found yet. Run a Deep Scan to
                    extract EXIF/XMP from RAW and JPEG files.
                  </div>
                ) : (
                  <div className="ins-bucket-list">
                    {insights.cameras.map((cam) => {
                      const widthPct = Math.max(
                        4,
                        Math.round((cam.count / maxCameraCount) * 100),
                      );
                      return (
                        <button
                          key={cam.label}
                          type="button"
                          className="ins-bucket-row"
                          onClick={() =>
                            onOpenMetadataFilter({
                              camera: cam.label,
                              label: `Camera: ${cam.label}`,
                            })
                          }
                        >
                          <div className="ins-bucket-top">
                            <span className="ins-bucket-name" title={cam.label}>
                              <CameraIcon size={14} />
                              <strong>{cam.label}</strong>
                            </span>
                            <span className="ins-bucket-stats">
                              <strong>{cam.count.toLocaleString()}</strong> ·{" "}
                              {formatBytes(cam.totalBytes)}
                              <ArrowRightIcon size={13} />
                            </span>
                          </div>
                          <div className="ins-bar-track" aria-hidden="true">
                            <div
                              className="ins-bar-fill ins-bar-fill--accent"
                              style={{ width: `${widthPct}%` }}
                            />
                          </div>
                        </button>
                      );
                    })}
                  </div>
                )}
              </Surface>

              {/* Lenses */}
              <Surface padding="md" className="ins-card" aria-label="Lens breakdown">
                <div className="ins-card-head">
                  <div>
                    <h2>Top Lenses</h2>
                    <p>Most used lenses across your indexed photography.</p>
                  </div>
                  <StatusBadge tone="neutral">
                    {insights.lenses.length} detected
                  </StatusBadge>
                </div>

                {insights.lenses.length === 0 ? (
                  <div className="ins-empty-inline">
                    No lens metadata recorded yet. Many camera RAW/JPEG files
                    populate lens data during a Deep Scan.
                  </div>
                ) : (
                  <div className="ins-bucket-list">
                    {insights.lenses.map((lens) => {
                      const widthPct = Math.max(
                        4,
                        Math.round((lens.count / maxLensCount) * 100),
                      );
                      return (
                        <button
                          key={lens.label}
                          type="button"
                          className="ins-bucket-row"
                          onClick={() =>
                            onOpenMetadataFilter({
                              lens: lens.label,
                              label: `Lens: ${lens.label}`,
                            })
                          }
                        >
                          <div className="ins-bucket-top">
                            <span className="ins-bucket-name" title={lens.label}>
                              <strong>{lens.label}</strong>
                            </span>
                            <span className="ins-bucket-stats">
                              <strong>{lens.count.toLocaleString()}</strong> ·{" "}
                              {formatBytes(lens.totalBytes)}
                              <ArrowRightIcon size={13} />
                            </span>
                          </div>
                          <div className="ins-bar-track" aria-hidden="true">
                            <div
                              className="ins-bar-fill ins-bar-fill--indigo"
                              style={{ width: `${widthPct}%` }}
                            />
                          </div>
                        </button>
                      );
                    })}
                  </div>
                )}
              </Surface>
            </div>
          )}

          {/* Workflow Split & Dynamic Range Row */}
          {showWorkflow && (
            <div className="ins-two-col">
              {/* Editing Software & Workflow */}
              <Surface padding="md" className="ins-card" aria-label="Editing software and workflow split">
                <div className="ins-card-head">
                  <div>
                    <h2>Editing Software &amp; Workflow</h2>
                    <p>
                      Original camera files separated from edited exports.
                    </p>
                  </div>
                </div>

                <div className="ins-split-bar" aria-hidden="true">
                  <div
                    className="ins-split-seg ins-split-seg--original"
                    style={{ width: `${originalPct}%` }}
                  />
                  <div
                    className="ins-split-seg ins-split-seg--edited"
                    style={{ width: `${editedPct}%` }}
                  />
                </div>

                <div className="ins-split-cards">
                  <button
                    type="button"
                    className="ins-stat-tile"
                    onClick={() =>
                      onOpenMetadataFilter({
                        editingSoftware: "__original__",
                        label: "Workflow: Original / Unedited",
                      })
                    }
                  >
                    <span className="ins-tile-dot ins-tile-dot--original" />
                    <div className="ins-tile-copy">
                      <span className="ins-tile-label">Original Camera Files</span>
                      <strong>
                        {insights.workflow.originalUnedited.toLocaleString()} (
                        {originalPct}%)
                      </strong>
                    </div>
                    <ArrowRightIcon size={14} />
                  </button>

                  <button
                    type="button"
                    className="ins-stat-tile"
                    onClick={() =>
                      onOpenMetadataFilter({
                        editingSoftware: "__edited__",
                        label: "Workflow: Edited Exports",
                      })
                    }
                  >
                    <span className="ins-tile-dot ins-tile-dot--edited" />
                    <div className="ins-tile-copy">
                      <span className="ins-tile-label">Edited Exports</span>
                      <strong>
                        {insights.workflow.editedCount.toLocaleString()} (
                        {editedPct}%)
                      </strong>
                    </div>
                    <ArrowRightIcon size={14} />
                  </button>
                </div>

                {insights.workflow.topSoftware.length > 0 && (
                  <div className="ins-software-chips">
                    {insights.workflow.topSoftware.map((sw) => (
                      <button
                        key={sw.label}
                        type="button"
                        className="ins-chip-btn"
                        title={`${sw.label} (${sw.count.toLocaleString()})`}
                        onClick={() =>
                          onOpenMetadataFilter({
                            editingSoftware: sw.label,
                            label: `Software: ${sw.label}`,
                          })
                        }
                      >
                        <span className="ins-chip-label">{sw.label}</span>
                        <span className="ins-chip-count">
                          {sw.count.toLocaleString()}
                        </span>
                      </button>
                    ))}
                  </div>
                )}
              </Surface>

              {/* Dynamic Range (HDR) Overview */}
              <Surface padding="md" className="ins-card" aria-label="Dynamic range overview">
                <div className="ins-card-head">
                  <div>
                    <h2>Dynamic Range (HDR)</h2>
                    <p>
                      True Native HDR encodings vs. HDR-capture SDR outputs.
                    </p>
                  </div>
                  <SparklesIcon size={17} />
                </div>

                <div className="ins-hdr-grid">
                  <button
                    type="button"
                    className="ins-hdr-card ins-hdr-card--native"
                    onClick={() =>
                      onOpenMetadataFilter({
                        hdrStatus: "hdr",
                        label: "Dynamic Range: Native HDR",
                      })
                    }
                  >
                    <span className="ins-hdr-label">Native HDR</span>
                    <strong className="ins-hdr-value">
                      {insights.hdr.nativeHdr.toLocaleString()}
                    </strong>
                    <span className="ins-hdr-sub">
                      {percentOf(insights.hdr.nativeHdr, insights.totalPhotos)}%
                      of library
                    </span>
                  </button>

                  <button
                    type="button"
                    className="ins-hdr-card ins-hdr-card--sdr"
                    onClick={() =>
                      onOpenMetadataFilter({
                        hdrStatus: "hdr_capture_sdr_output",
                        label: "Dynamic Range: HDR Capture (SDR)",
                      })
                    }
                  >
                    <span className="ins-hdr-label">HDR Capture (SDR)</span>
                    <strong className="ins-hdr-value">
                      {insights.hdr.hdrCaptureSdr.toLocaleString()}
                    </strong>
                    <span className="ins-hdr-sub">
                      {percentOf(
                        insights.hdr.hdrCaptureSdr,
                        insights.totalPhotos,
                      )}
                      % of library
                    </span>
                  </button>

                  <button
                    type="button"
                    className="ins-hdr-card"
                    onClick={() =>
                      onOpenMetadataFilter({
                        hdrStatus: "unknown",
                        label: "Dynamic Range: Standard / Unknown",
                      })
                    }
                  >
                    <span className="ins-hdr-label">Standard / Unknown</span>
                    <strong className="ins-hdr-value">
                      {insights.hdr.standardOrUnknown.toLocaleString()}
                    </strong>
                    <span className="ins-hdr-sub">
                      {percentOf(
                        insights.hdr.standardOrUnknown,
                        insights.totalPhotos,
                      )}
                      % of library
                    </span>
                  </button>
                </div>
              </Surface>
            </div>
          )}

          {/* Metadata Health & Format Storage Row */}
          {showHealth && (
            <div className="ins-two-col">
              {/* Metadata Health */}
              <Surface padding="md" className="ins-card" aria-label="Metadata health">
                <div className="ins-card-head">
                  <div>
                    <h2>Metadata Extraction Health</h2>
                    <p>
                      EXIF, XMP, IPTC, ICC, and RAW container parsing coverage.
                    </p>
                  </div>
                  {unverifiedCount > 0 ? (
                    <Button
                      size="sm"
                      variant="secondary"
                      leadingIcon={<ScanCenterIcon size={14} />}
                      disabled={isScanning}
                      onClick={() =>
                        onStartDeepScan(
                          insights.rootsNeedingDeepScan.length > 0
                            ? insights.rootsNeedingDeepScan
                            : undefined,
                        )
                      }
                    >
                      Deep Scan Incomplete ({unverifiedCount.toLocaleString()})
                    </Button>
                  ) : (
                    <StatusBadge tone="success">
                      <CheckCircleIcon size={12} /> All Verified
                    </StatusBadge>
                  )}
                </div>

                <div className="ins-health-grid">
                  {(
                    [
                      {
                        key: "complete",
                        label: "Complete",
                        count: insights.health.complete,
                        tone: "success",
                      },
                      {
                        key: "partial",
                        label: "Partial",
                        count: insights.health.partial,
                        tone: "warning",
                      },
                      {
                        key: "failed",
                        label: "Failed",
                        count: insights.health.failed,
                        tone: "danger",
                      },
                      {
                        key: "unsupported",
                        label: "Unsupported",
                        count: insights.health.unsupported,
                        tone: "neutral",
                      },
                      {
                        key: "not_inspected",
                        label: "Not Inspected",
                        count: insights.health.notInspected,
                        tone: "neutral",
                      },
                    ] as const
                  ).map((item) => (
                    <button
                      key={item.key}
                      type="button"
                      className={`ins-health-tile ins-health-tile--${item.tone}`}
                      onClick={() =>
                        onOpenMetadataFilter({
                          metadataStatus: item.key,
                          label: `Metadata Status: ${item.label}`,
                        })
                      }
                    >
                      <span className="ins-health-label">{item.label}</span>
                      <strong className="ins-health-value">
                        {item.count.toLocaleString()}
                      </strong>
                      <span className="ins-health-pct">
                        {percentOf(item.count, insights.totalPhotos)}%
                      </span>
                    </button>
                  ))}
                </div>
              </Surface>

              {/* Format & Storage Distribution */}
              <Surface padding="md" className="ins-card" aria-label="Format and storage distribution">
                <div className="ins-card-head">
                  <div>
                    <h2>Format &amp; Storage Distribution</h2>
                    <p>Disk footprint and file count by image format group.</p>
                  </div>
                  <StatusBadge tone="neutral">
                    {formatBytes(insights.totalBytes)}
                  </StatusBadge>
                </div>

                <div className="ins-bucket-list">
                  {insights.formats.map((fmt) => {
                    const widthPct = Math.max(
                      4,
                      Math.round((fmt.totalBytes / maxFormatBytes) * 100),
                    );
                    const filterKey =
                      fmt.label === "RAW" ||
                      fmt.label === "JPEG" ||
                      fmt.label === "HEIC" ||
                      fmt.label === "PNG" ||
                      fmt.label === "WEBP"
                        ? fmt.label
                        : "OTHER";
                    return (
                      <button
                        key={fmt.label}
                        type="button"
                        className="ins-bucket-row"
                        onClick={() => onOpenLibraryFilter(filterKey)}
                      >
                        <div className="ins-bucket-top">
                          <span className="ins-bucket-name">
                            <strong>{fmt.label}</strong>
                            <span className="ins-bucket-sub">
                              {percentOf(fmt.count, insights.totalPhotos)}% of
                              files
                            </span>
                          </span>
                          <span className="ins-bucket-stats">
                            {fmt.count.toLocaleString()} files ·{" "}
                            <strong>{formatBytes(fmt.totalBytes)}</strong>
                            <ArrowRightIcon size={13} />
                          </span>
                        </div>
                        <div className="ins-bar-track" aria-hidden="true">
                          <div
                            className="ins-bar-fill ins-bar-fill--success"
                            style={{ width: `${widthPct}%` }}
                          />
                        </div>
                      </button>
                    );
                  })}
                </div>
              </Surface>
            </div>
          )}
        </>
      )}
    </div>
  );
}

export const InsightsPage = memo(InsightsPageInner);
