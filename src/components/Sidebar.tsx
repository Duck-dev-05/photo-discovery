import type { ReactNode } from "react";
import { isScanActive } from "../api/tauri";
import type { LibraryStats, NavSection, ScanStatusSnapshot } from "../types";
import {
  CalendarIcon,
  CameraIcon,
  ClockIcon,
  CopyLayersIcon,
  FoldersIcon,
  OverviewIcon,
  PanelLeftIcon,
  PhotoLibraryIcon,
  ScanCenterIcon,
  SettingsIcon,
} from "./Icons";
import { ProgressBar } from "./ui";
import { resolveScanProgressPercent } from "./ScanPopup";

interface NavItemConfig {
  id: NavSection;
  label: string;
  shortcut: string;
  icon: ReactNode;
}

const PRIMARY_NAV_ITEMS: NavItemConfig[] = [
  {
    id: "overview",
    label: "Overview",
    shortcut: "Alt+1",
    icon: <OverviewIcon size={17} />,
  },
  {
    id: "library",
    label: "Photo Library",
    shortcut: "Alt+2",
    icon: <PhotoLibraryIcon size={17} />,
  },
  {
    id: "timeline",
    label: "Timeline",
    shortcut: "Alt+3",
    icon: <CalendarIcon size={17} />,
  },
  {
    id: "duplicates",
    label: "Duplicates",
    shortcut: "Alt+4",
    icon: <CopyLayersIcon size={17} />,
  },
  {
    id: "insights",
    label: "Insights",
    shortcut: "Alt+5",
    icon: <CameraIcon size={17} />,
  },
  {
    id: "folders",
    label: "Folders",
    shortcut: "Alt+6",
    icon: <FoldersIcon size={17} />,
  },
];

const UTILITY_NAV_ITEMS: NavItemConfig[] = [
  {
    id: "activity",
    label: "Activity",
    shortcut: "Alt+7",
    icon: <ClockIcon size={17} />,
  },
  {
    id: "settings",
    label: "Settings",
    shortcut: "Alt+8",
    icon: <SettingsIcon size={17} />,
  },
];

export interface SidebarProps {
  activeSection: NavSection;
  collapsed: boolean;
  stats: LibraryStats;
  scanStatus: ScanStatusSnapshot;
  isCancelling: boolean;
  onSelectSection: (section: NavSection) => void;
  onOpenScanPopup: () => void;
  onToggleCollapse: () => void;
}

function getIndicatorMeta(
  scanStatus: ScanStatusSnapshot,
  isCancelling: boolean,
  stats: LibraryStats,
) {
  const { state, photosIndexed, errorCount } = scanStatus;

  if (isCancelling) {
    return {
      dotClass: "status-dot--warn",
      statusText: "Stopping",
      subText: `${photosIndexed.toLocaleString()} indexed · Click for details`,
      tooltip: "Stopping scan — click to open scan details",
      tone: "warning" as const,
      showProgress: true,
    };
  }

  switch (state) {
    case "preparing":
    case "scanning":
      return {
        dotClass: "status-dot--active",
        statusText: state === "preparing" ? "Preparing" : "Scanning",
        subText: `${photosIndexed.toLocaleString()} indexed · Click to view`,
        tooltip: `Scanning in background (${photosIndexed.toLocaleString()} images indexed) — click to open scan details`,
        tone: "accent" as const,
        showProgress: true,
      };
    case "paused":
      return {
        dotClass: "status-dot--warn",
        statusText: "Paused",
        subText: `${photosIndexed.toLocaleString()} indexed · Click to resume`,
        tooltip: "Scan paused — click to resume or view details",
        tone: "warning" as const,
        showProgress: false,
      };
    case "completed":
      return {
        dotClass: errorCount > 0 ? "status-dot--warn" : "status-dot--ok",
        statusText: errorCount > 0 ? "Completed*" : "Completed",
        subText: `${photosIndexed.toLocaleString()} indexed · Click for summary`,
        tooltip: "Last scan completed — click to view summary or start a new scan",
        tone: errorCount > 0 ? ("warning" as const) : ("success" as const),
        showProgress: false,
      };
    case "interrupted":
      return {
        dotClass: "status-dot--warn",
        statusText: "Stopped",
        subText: `${photosIndexed.toLocaleString()} indexed · Click for details`,
        tooltip: "Scan stopped early — click to view details",
        tone: "warning" as const,
        showProgress: false,
      };
    case "failed":
      return {
        dotClass: "status-dot--danger",
        statusText: "Failed",
        subText: "Click to inspect scan error",
        tooltip: "Last scan failed — click to view details",
        tone: "danger" as const,
        showProgress: false,
      };
    default:
      return {
        dotClass: stats.photoCount > 0 ? "status-dot--ok" : "",
        statusText: "No active scan",
        subText:
          stats.photoCount > 0
            ? `${stats.photoCount.toLocaleString()} photos · Click to scan`
            : "Click to start scanning",
        tooltip: "No active scan — click to open scan dialog",
        tone: "neutral" as const,
        showProgress: false,
      };
  }
}

export function Sidebar({
  activeSection,
  collapsed,
  stats,
  scanStatus,
  isCancelling,
  onSelectSection,
  onOpenScanPopup,
  onToggleCollapse,
}: SidebarProps) {
  const indicator = getIndicatorMeta(scanStatus, isCancelling, stats);
  const progressValue = resolveScanProgressPercent(scanStatus);
  const showScanCard =
    isScanActive(scanStatus.state) ||
    isCancelling ||
    scanStatus.state === "failed";

  return (
    <aside
      className={`sidebar ${collapsed ? "sidebar--collapsed" : ""}`}
      aria-label="Primary navigation"
    >
      <div className="sidebar-brand">
        <div className="sidebar-brand-left">
          <div className="sidebar-brand-mark" aria-hidden="true">
            <img
              src="/logo.svg"
              alt=""
              width={32}
              height={32}
              className="sidebar-brand-logo"
            />
          </div>
          {!collapsed && (
            <div className="sidebar-brand-text">
              <div className="sidebar-brand-title">
                Photo
                <br />
                Discovery
              </div>
            </div>
          )}
        </div>
        <button
          type="button"
          className="icon-btn"
          onClick={onToggleCollapse}
          title={collapsed ? "Expand sidebar" : "Collapse sidebar"}
          aria-label={collapsed ? "Expand sidebar" : "Collapse sidebar"}
        >
          <PanelLeftIcon size={15} />
        </button>
      </div>

      <nav className="sidebar-nav" aria-label="Workspace">
        {PRIMARY_NAV_ITEMS.map((item) => {
          const isActive = activeSection === item.id;
          return (
            <button
              key={item.id}
              type="button"
              className={`nav-item ${isActive ? "nav-item--active" : ""}`}
              aria-current={isActive ? "page" : undefined}
              title={
                collapsed ? `${item.label} (${item.shortcut})` : item.shortcut
              }
              onClick={() => onSelectSection(item.id)}
            >
              <span className="nav-item-icon">{item.icon}</span>
              {!collapsed && (
                <>
                  <span className="nav-item-label">{item.label}</span>
                  <span className="nav-item-shortcut">{item.shortcut}</span>
                </>
              )}
            </button>
          );
        })}
      </nav>

      <div className="sidebar-spacer" />

      <nav className="sidebar-nav sidebar-nav--utility" aria-label="System">
        {UTILITY_NAV_ITEMS.map((item) => {
          const isActive = activeSection === item.id;
          return (
            <button
              key={item.id}
              type="button"
              className={`nav-item ${isActive ? "nav-item--active" : ""}`}
              aria-current={isActive ? "page" : undefined}
              title={
                collapsed ? `${item.label} (${item.shortcut})` : item.shortcut
              }
              onClick={() => onSelectSection(item.id)}
            >
              <span className="nav-item-icon">{item.icon}</span>
              {!collapsed && (
                <>
                  <span className="nav-item-label">{item.label}</span>
                  <span className="nav-item-shortcut">{item.shortcut}</span>
                </>
              )}
            </button>
          );
        })}
      </nav>

      <div className="sidebar-footer">
        {showScanCard ? (
          collapsed ? (
            <button
              type="button"
              className="sidebar-scan-pill-collapsed"
              onClick={onOpenScanPopup}
              title={indicator.tooltip}
              aria-label={indicator.tooltip}
            >
              <ScanCenterIcon size={16} />
              <span
                className={`status-dot sidebar-scan-collapsed-dot ${indicator.dotClass}`.trim()}
                aria-hidden="true"
              />
            </button>
          ) : (
            <button
              type="button"
              className={`sidebar-status-card sidebar-status-card--interactive${
                indicator.showProgress ? " sidebar-status-card--active" : ""
              }`}
              onClick={onOpenScanPopup}
              title={indicator.tooltip}
              aria-label={indicator.tooltip}
            >
              <div className="sidebar-status-top">
                <span className="sidebar-status-label">Scan</span>
                <span className="sidebar-status-value">
                  <span
                    className={`status-dot ${indicator.dotClass}`.trim()}
                    aria-hidden="true"
                  />
                  {indicator.statusText}
                </span>
              </div>

              {indicator.showProgress && (
                <div className="sidebar-status-progress">
                  <ProgressBar
                    value={progressValue}
                    tone={indicator.tone}
                    label="Background scan progress"
                  />
                </div>
              )}

              <div className="sidebar-status-meta">{indicator.subText}</div>
            </button>
          )
        ) : (
          <button
            type="button"
            className="sidebar-ready-footer"
            onClick={onOpenScanPopup}
            title={indicator.tooltip}
          >
            <span className="sidebar-ready-row">
              <span
                className={`status-dot ${
                  indicator.dotClass || "status-dot--ok"
                }`.trim()}
                aria-hidden="true"
              />
              {!collapsed && <span>Ready</span>}
            </span>
            {!collapsed && (
              <span className="sidebar-version-label">v0.1.0</span>
            )}
          </button>
        )}
      </div>
    </aside>
  );
}
