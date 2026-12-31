import { memo, useCallback, useEffect, useRef, useState } from "react";
import {
  clearThumbnailCache,
  formatAppError,
  getStorageDiagnostics,
  openAppDataFolder,
  saveExportFile,
  vacuumDatabase,
  type StorageDiagnostics,
} from "../api/tauri";
import type {
  AppPreferences,
  DeviceProfile,
  NavSection,
  ThemePreference,
} from "../types";
import {
  CheckCircleIcon,
  CloseIcon,
  ClockIcon,
  CommandIcon,
  DownloadIcon,
  EditIcon,
  FoldersIcon,
  MonitorIcon,
  RefreshIcon,
  ShieldCheckIcon,
} from "../components/Icons";
import { Button, Dialog, StatusBadge } from "../components/ui";
import "./settings.css";

export interface SettingsPageProps {
  deviceProfile: DeviceProfile;
  osLabel: string | null;
  isScanning: boolean;
  onUpdateDeviceName: (displayName: string) => void;
  preferences: AppPreferences;
  customExclusions: string[];
  onUpdatePreferences: (patch: Partial<AppPreferences>) => void;
  onUpdateCustomExclusions: (next: string[]) => void;
  onResetPreferences: () => void;
  onNavigate?: (section: NavSection) => void;
}

type SettingsTab = "general" | "library" | "storage" | "performance" | "about";

const HORIZONTAL_TABS: { id: SettingsTab; label: string }[] = [
  { id: "general", label: "General" },
  { id: "library", label: "Library" },
  { id: "storage", label: "Storage & Health" },
  { id: "performance", label: "Performance" },
  { id: "about", label: "About" },
];

const STARTUP_OPTIONS: { value: NavSection; label: string }[] = [
  { value: "overview", label: "Overview" },
  { value: "library", label: "Photo Library" },
  { value: "timeline", label: "Timeline" },
  { value: "duplicates", label: "Duplicates" },
  { value: "insights", label: "Insights" },
  { value: "folders", label: "Folders" },
  { value: "activity", label: "Activity" },
];

const SUPPORTED_FORMATS = [
  "JPG",
  "JPEG",
  "HEIC",
  "HEIF",
  "AVIF",
  "PNG",
  "WEBP",
  "BMP",
  "GIF",
  "TIFF",
  "TIF",
  "ARW",
  "CR2",
  "CR3",
  "NEF",
  "NRW",
  "RAF",
  "DNG",
  "SRF",
  "SR2",
  "ORF",
  "RW2",
  "PEF",
];

const BUILTIN_EXCLUSIONS = [
  "System Volume Information",
  "$Recycle.Bin",
  "Windows",
  "Program Files",
  "Program Files (x86)",
  "ProgramData",
  "Recovery",
  ".Trash",
  ".Trashes",
  ".Spotlight-V100",
  ".fseventsd",
  "lost+found",
  ".cache",
  "node_modules",
  ".git",
];

const EXCLUSION_PRESETS = ["Cache", "Temp", "Thumbnails", "Exports", "Screenshots"];

const ENGINE_SPECS = [
  { label: "Hash Workers", value: "Up to 4 parallel threads" },
  { label: "Batch Commit Size", value: "250 photos / transaction" },
  { label: "SQLite Read Pool", value: "6 concurrent WAL readers" },
  { label: "Thumbnail Cache Cap", value: "2 GiB LRU eviction" },
  { label: "Live Sync Debounce", value: "1.5 s (64 dirty paths / root)" },
  { label: "Metadata Scan Cap", value: "2 MiB bounded read-only" },
];

const TECH_STACK = [
  { layer: "Desktop Shell", tech: "Tauri v2", detail: "Native windowing, IPC & custom image protocol" },
  { layer: "Frontend", tech: "React 19 · TypeScript", detail: "Fluent / Mica desktop UI & zero-dep exports" },
  { layer: "Backend Core", tech: "Rust (Edition 2024)", detail: "Multi-threaded scanner, hashing & file ops" },
  { layer: "Database", tech: "SQLite (WAL + FTS5)", detail: "Bundled local catalog with full-text search" },
  { layer: "Duplicate Engine", tech: "BLAKE3", detail: "Streaming cryptographic content hashing" },
  { layer: "Metadata & HDR", tech: "EXIF · XMP · IPTC · ICC", detail: "Tolerant TIFF fallback, Gain Maps & PQ/HLG" },
];

const ABOUT_HIGHLIGHTS = [
  {
    title: "23 Photo & RAW Formats",
    desc: "Indexes JPEG, PNG, WebP, HEIC/HEIF, AVIF, TIFF, and 12 major Camera RAW formats.",
  },
  {
    title: "Metadata & Native HDR Intelligence",
    desc: "Separates capture devices from editing software with provenance tracking and HDR classification.",
  },
  {
    title: "Exact Duplicate Management",
    desc: "BLAKE3 grouping with reclaimable storage metrics, side-by-side compare, and last-copy protection.",
  },
  {
    title: "3-Layer Live Folder Sync",
    desc: "Real-time debounced watcher, periodic verification, and non-blocking startup recovery.",
  },
  {
    title: "Offline Reports & Exports",
    desc: "Built-in Excel (.xlsx) and PDF (.pdf) report builders with clickable photo links and zero cloud calls.",
  },
  {
    title: "Cross-Platform Native OS Actions",
    desc: "Native Trash/Recycle Bin and File Manager reveal on Windows, macOS, and Linux.",
  },
];

const SHORTCUTS = [
  { keys: "Alt + 1", desc: "Go to Overview" },
  { keys: "Alt + 2", desc: "Go to Photo Library" },
  { keys: "Alt + 3", desc: "Go to Timeline" },
  { keys: "Alt + 4", desc: "Go to Duplicates" },
  { keys: "Alt + 5", desc: "Go to Insights" },
  { keys: "Alt + 6", desc: "Go to Folders" },
  { keys: "Alt + 7", desc: "Go to Activity" },
  { keys: "Alt + 8", desc: "Go to Settings" },
  { keys: "Space", desc: "Open Lightbox Viewer" },
  { keys: "← / →", desc: "Previous / Next photo in Lightbox" },
  { keys: "+ / - / 0", desc: "Zoom in / out / reset in Lightbox" },
  { keys: "Esc", desc: "Close Lightbox or dialog" },
];

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let i = 0;
  while (value >= 1024 && i < units.length - 1) {
    value /= 1024;
    i += 1;
  }
  return `${value >= 10 || i === 0 ? value.toFixed(0) : value.toFixed(1)} ${units[i]}`;
}

function formatProfileDate(timestamp: number | null): string {
  if (!timestamp || !Number.isFinite(timestamp)) return "Not available";
  return new Date(timestamp * 1000).toLocaleDateString([], {
    month: "short",
    day: "numeric",
    year: "numeric",
  });
}

function SettingsPageInner({
  deviceProfile,
  osLabel,
  isScanning,
  onUpdateDeviceName,
  preferences,
  customExclusions,
  onUpdatePreferences,
  onUpdateCustomExclusions,
  onResetPreferences,
  onNavigate,
}: SettingsPageProps) {
  const [activeTab, setActiveTab] = useState<SettingsTab>("general");
  const [confirmResetOpen, setConfirmResetOpen] = useState(false);
  const [confirmClearThumbsOpen, setConfirmClearThumbsOpen] = useState(false);
  const [confirmRemoveExclusion, setConfirmRemoveExclusion] = useState<string | null>(null);
  const [confirmSaveName, setConfirmSaveName] = useState<string | null>(null);
  const [newExclusion, setNewExclusion] = useState("");
  const [editingName, setEditingName] = useState(false);
  const [nameDraft, setNameDraft] = useState(deviceProfile.displayName);
  const [maintBusy, setMaintBusy] = useState(false);
  const [maintNotice, setMaintNotice] = useState<string | null>(null);
  const [diagnostics, setDiagnostics] = useState<StorageDiagnostics | null>(null);
  const [diagLoading, setDiagLoading] = useState(false);
  const [copiedDiag, setCopiedDiag] = useState(false);
  const nameInputRef = useRef<HTMLInputElement>(null);

  const handleCopyAboutSummary = async () => {
    const lines = [
      `Photo Discovery v0.1.0`,
      `Device: ${deviceProfile.displayName}`,
      `OS: ${osLabel || "Desktop"}`,
      `Profile Created: ${formatProfileDate(deviceProfile.createdAt)}`,
      `Storage: Local SQLite v${diagnostics?.schemaVersion ?? 9} (WAL) · Offline`,
      ...(diagnostics
        ? [
            `Catalog: ${diagnostics.photoCount.toLocaleString()} photos, ${diagnostics.folderCount.toLocaleString()} folders, ${diagnostics.rootCount} roots`,
            `DB Size: ${formatBytes(diagnostics.dbSizeBytes)} (Integrity: ${diagnostics.integrityOk ? "OK" : "Check Failed"})`,
            `Thumbnails: ${diagnostics.thumbCacheFiles.toLocaleString()} files (${formatBytes(diagnostics.thumbCacheBytes)})`,
          ]
        : []),
    ];
    try {
      await navigator.clipboard.writeText(lines.join("\n"));
      setCopiedDiag(true);
      setTimeout(() => setCopiedDiag(false), 2000);
    } catch {
      // Clipboard unavailable
    }
  };

  const loadDiagnostics = useCallback(async () => {
    setDiagLoading(true);
    try {
      const data = await getStorageDiagnostics();
      setDiagnostics(data);
    } catch {
      // Non-fatal in browser preview
    } finally {
      setDiagLoading(false);
    }
  }, []);

  useEffect(() => {
    if (activeTab === "storage" || activeTab === "about") {
      void loadDiagnostics();
    }
  }, [activeTab, loadDiagnostics]);

  const handleClearThumbnails = async () => {
    setMaintBusy(true);
    setMaintNotice(null);
    try {
      const removed = await clearThumbnailCache();
      setMaintNotice(
        removed > 0
          ? `Cleared ${removed.toLocaleString()} cached thumbnail${removed === 1 ? "" : "s"}.`
          : "Thumbnail cache is already clean.",
      );
      void loadDiagnostics();
    } catch (err) {
      setMaintNotice(formatAppError(err));
    } finally {
      setMaintBusy(false);
    }
  };

  const handleVacuumDatabase = async () => {
    setMaintBusy(true);
    setMaintNotice(null);
    try {
      await vacuumDatabase();
      setMaintNotice("Database compacted and verified (PRAGMA quick_check OK).");
      void loadDiagnostics();
    } catch (err) {
      setMaintNotice(formatAppError(err));
    } finally {
      setMaintBusy(false);
    }
  };

  const handleOpenAppData = async () => {
    setMaintNotice(null);
    try {
      await openAppDataFolder();
    } catch (err) {
      setMaintNotice(formatAppError(err));
    }
  };

  const handleExportSettingsBackup = async () => {
    setMaintBusy(true);
    setMaintNotice(null);
    try {
      const payload = JSON.stringify(
        {
          exportedAt: new Date().toISOString(),
          appVersion: "0.1.0",
          deviceProfile,
          preferences,
          customExclusions,
        },
        null,
        2,
      );
      const bytes = new TextEncoder().encode(payload);
      const saved = await saveExportFile({
        defaultName: "picturescan-settings-backup.json",
        filterName: "JSON Settings Backup",
        extension: "json",
        mimeType: "application/json",
        bytes,
      });
      if (saved) {
        setMaintNotice(`Settings backup saved to ${saved}`);
      }
    } catch (err) {
      setMaintNotice(formatAppError(err));
    } finally {
      setMaintBusy(false);
    }
  };

  useEffect(() => {
    if (!editingName) {
      setNameDraft(deviceProfile.displayName);
    }
  }, [deviceProfile.displayName, editingName]);

  useEffect(() => {
    if (editingName) {
      requestAnimationFrame(() => {
        nameInputRef.current?.focus();
        nameInputRef.current?.select();
      });
    }
  }, [editingName]);

  const handleSaveDeviceName = () => {
    const trimmed = nameDraft.trim();
    if (trimmed.length === 0 || trimmed === deviceProfile.displayName) {
      setNameDraft(deviceProfile.displayName);
      setEditingName(false);
      return;
    }
    setConfirmSaveName(trimmed);
  };

  const handleCancelDeviceName = () => {
    setNameDraft(deviceProfile.displayName);
    setEditingName(false);
  };

  const addExclusion = (rawOverride?: string) => {
    const trimmed = (rawOverride ?? newExclusion).trim();
    if (!trimmed) return;
    const exists =
      customExclusions.some((e) => e.toLowerCase() === trimmed.toLowerCase()) ||
      BUILTIN_EXCLUSIONS.some((e) => e.toLowerCase() === trimmed.toLowerCase());
    if (exists) {
      if (!rawOverride) setNewExclusion("");
      return;
    }
    onUpdateCustomExclusions([...customExclusions, trimmed]);
    if (!rawOverride) setNewExclusion("");
  };

  return (
    <div className="page-container page-container--dashboard st-page">
      <header className="st-header">
        <div>
          <h1>Settings</h1>
          <p>Customize your Photo Discovery experience</p>
        </div>
      </header>

      <nav className="st-tabs" role="tablist" aria-label="Settings categories">
        {HORIZONTAL_TABS.map((tab) => {
          const active = activeTab === tab.id;
          return (
            <button
              key={tab.id}
              type="button"
              role="tab"
              aria-selected={active}
              className={`st-tab${active ? " is-active" : ""}`}
              onClick={() => setActiveTab(tab.id)}
            >
              {tab.label}
            </button>
          );
        })}
      </nav>

      {/* General Tab — 3-Column Card Layout matching mockup */}
      {activeTab === "general" && (
        <div className="st-general-grid">
          {/* Card 1: Device Profile */}
          <section className="st-card st-device-card" aria-label="Device profile">
            <h2 className="st-card-title">Device Profile</h2>

            <div className="st-device-center">
              <div className="st-device-avatar" aria-hidden="true">
                <MonitorIcon size={30} />
              </div>

              {editingName ? (
                <div className="st-rename-form">
                  <input
                    ref={nameInputRef}
                    type="text"
                    className="st-input"
                    value={nameDraft}
                    maxLength={48}
                    onChange={(e) => setNameDraft(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") handleSaveDeviceName();
                      if (e.key === "Escape") handleCancelDeviceName();
                    }}
                    aria-label="Device display name"
                  />
                  <div className="st-rename-actions">
                    <Button variant="primary" size="sm" onClick={handleSaveDeviceName}>
                      Save
                    </Button>
                    <Button variant="secondary" size="sm" onClick={handleCancelDeviceName}>
                      Cancel
                    </Button>
                  </div>
                </div>
              ) : (
                <>
                  <strong className="st-device-name">{deviceProfile.displayName}</strong>
                  <span className="st-device-os">{osLabel || "Desktop"}</span>
                  <Button
                    variant="secondary"
                    size="sm"
                    leadingIcon={<EditIcon size={13} />}
                    onClick={() => setEditingName(true)}
                  >
                    Change Name
                  </Button>
                </>
              )}
            </div>
          </section>

          {/* Card 2: Preferences & Theme */}
          <section className="st-card" aria-label="General preferences">
            <h2 className="st-card-title">Preferences</h2>

            <div className="st-pref-list">
              <label className="st-toggle-row">
                <span>Confirm Before Cancel</span>
                <input
                  type="checkbox"
                  className="st-switch"
                  checked={preferences.confirmBeforeCancel}
                  onChange={(e) =>
                    onUpdatePreferences({ confirmBeforeCancel: e.target.checked })
                  }
                />
              </label>

              <label className="st-toggle-row">
                <span>Show Detailed Paths</span>
                <input
                  type="checkbox"
                  className="st-switch"
                  checked={preferences.showDetailedPaths}
                  onChange={(e) =>
                    onUpdatePreferences({ showDetailedPaths: e.target.checked })
                  }
                />
              </label>

              <div className="st-select-row">
                <label htmlFor="st-startup-select">Startup View</label>
                <select
                  id="st-startup-select"
                  className="st-select"
                  value={preferences.startupSection}
                  onChange={(e) =>
                    onUpdatePreferences({
                      startupSection: e.target.value as NavSection,
                    })
                  }
                >
                  {STARTUP_OPTIONS.map((opt) => (
                    <option key={opt.value} value={opt.value}>
                      {opt.label}
                    </option>
                  ))}
                </select>
              </div>

              <div className="st-select-row">
                <label htmlFor="st-theme-select">Theme</label>
                <select
                  id="st-theme-select"
                  className="st-select"
                  value={preferences.theme}
                  onChange={(e) =>
                    onUpdatePreferences({
                      theme: e.target.value as ThemePreference,
                    })
                  }
                >
                  <option value="system">System</option>
                  <option value="light">Light</option>
                  <option value="dark">Dark</option>
                </select>
              </div>
            </div>
          </section>

          {/* Card 3: Library Maintenance */}
          <section className="st-card" aria-label="Library maintenance">
            <div>
              <h2 className="st-card-title">Library Maintenance</h2>
              <p className="st-card-sub">Keep your library in the best condition</p>
            </div>

            <div className="st-maint-actions">
              <button
                type="button"
                className="st-maint-btn"
                onClick={() => setConfirmClearThumbsOpen(true)}
                disabled={isScanning || maintBusy}
              >
                <FoldersIcon size={15} />
                <span>Clean Thumbnails</span>
              </button>

              <button
                type="button"
                className="st-maint-btn"
                onClick={() => void handleVacuumDatabase()}
                disabled={isScanning || maintBusy}
              >
                <ClockIcon size={15} />
                <span>Vacuum Database</span>
              </button>

              <button
                type="button"
                className="st-maint-btn"
                onClick={() => setConfirmResetOpen(true)}
                disabled={isScanning || maintBusy}
              >
                <ShieldCheckIcon size={15} />
                <span>Reset Preferences</span>
              </button>

              {maintNotice && (
                <p className="st-card-sub" role="status">
                  {maintNotice}
                </p>
              )}
            </div>
          </section>
        </div>
      )}

      {/* Library Tab: Formats & Exclusions */}
      {activeTab === "library" && (
        <div className="st-two-col">
          <section className="st-card">
            <div>
              <h2 className="st-card-title">Supported Image Formats</h2>
              <p className="st-card-sub">
                {SUPPORTED_FORMATS.length} raster and camera RAW formats indexed in read-only mode.
              </p>
            </div>
            <div className="st-pill-wrap">
              {SUPPORTED_FORMATS.map((fmt) => (
                <span key={fmt} className="st-format-pill">
                  {fmt}
                </span>
              ))}
            </div>
          </section>

          <section className="st-card">
            <div>
              <h2 className="st-card-title">Excluded Folders</h2>
              <p className="st-card-sub">
                Folders skipped automatically during scans.
              </p>
            </div>

            <div className="st-add-row">
              <input
                type="text"
                className="st-input"
                placeholder="Folder name to skip (e.g. Cache, Temp)..."
                value={newExclusion}
                onChange={(e) => setNewExclusion(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") addExclusion();
                }}
              />
              <Button variant="primary" size="sm" onClick={() => addExclusion()}>
                Add
              </Button>
            </div>

            <div className="st-preset-row">
              <span className="st-preset-label">Quick add:</span>
              {EXCLUSION_PRESETS.filter(
                (p) => !customExclusions.some((e) => e.toLowerCase() === p.toLowerCase()),
              ).map((preset) => (
                <button
                  key={preset}
                  type="button"
                  className="st-preset-btn"
                  onClick={() => addExclusion(preset)}
                >
                  + {preset}
                </button>
              ))}
            </div>

            {customExclusions.length > 0 && (
              <div className="st-pill-wrap">
                {customExclusions.map((item) => (
                  <span key={item} className="st-excl-pill st-excl-pill--custom">
                    {item}
                    <button
                      type="button"
                      aria-label={`Remove ${item}`}
                      onClick={() => setConfirmRemoveExclusion(item)}
                    >
                      <CloseIcon size={11} />
                    </button>
                  </span>
                ))}
              </div>
            )}

            <div className="st-pill-wrap">
              {BUILTIN_EXCLUSIONS.map((item) => (
                <span key={item} className="st-excl-pill">
                  {item}
                </span>
              ))}
            </div>
          </section>
        </div>
      )}

      {/* Storage & Health Tab */}
      {activeTab === "storage" && (
        <div className="st-two-col">
          <section className="st-card" aria-label="Storage diagnostics">
            <div className="st-about-head">
              <div>
                <h2 className="st-card-title">Catalog &amp; Cache Diagnostics</h2>
                <p className="st-card-sub">
                  Live SQLite health, schema version, and thumbnail disk usage.
                </p>
              </div>
              <Button
                variant="secondary"
                size="sm"
                leadingIcon={<RefreshIcon size={13} />}
                onClick={() => void loadDiagnostics()}
                disabled={diagLoading}
              >
                {diagLoading ? "Checking..." : "Refresh"}
              </Button>
            </div>

            {diagnostics ? (
              <>
                <div className="st-diag-grid">
                  <div className="st-diag-tile">
                    <span className="st-diag-label">Catalog DB Size</span>
                    <strong>{formatBytes(diagnostics.dbSizeBytes)}</strong>
                    <span className="st-diag-sub">
                      Schema v{diagnostics.schemaVersion} · WAL
                    </span>
                  </div>
                  <div className="st-diag-tile">
                    <span className="st-diag-label">DB Integrity</span>
                    <StatusBadge tone={diagnostics.integrityOk ? "success" : "danger"}>
                      {diagnostics.integrityOk ? "Healthy" : "Check Failed"}
                    </StatusBadge>
                    <span className="st-diag-sub">
                      {diagnostics.photoCount.toLocaleString()} photos ·{" "}
                      {diagnostics.rootCount} roots
                    </span>
                  </div>
                  <div className="st-diag-tile">
                    <span className="st-diag-label">Thumbnail Cache</span>
                    <strong>{formatBytes(diagnostics.thumbCacheBytes)}</strong>
                    <span className="st-diag-sub">
                      {diagnostics.thumbCacheFiles.toLocaleString()} files cached
                    </span>
                  </div>
                  <div className="st-diag-tile">
                    <span className="st-diag-label">Scan History</span>
                    <strong>{diagnostics.sessionCount.toLocaleString()}</strong>
                    <span className="st-diag-sub">
                      {diagnostics.folderCount.toLocaleString()} indexed folders
                    </span>
                  </div>
                </div>

                <div className="st-cache-bar-wrap">
                  <div className="st-cache-bar-head">
                    <span>Thumbnail Cache Budget</span>
                    <span>
                      {formatBytes(diagnostics.thumbCacheBytes)} /{" "}
                      {formatBytes(diagnostics.thumbCacheBudgetBytes)}
                    </span>
                  </div>
                  <div className="st-cache-bar-track" aria-hidden="true">
                    <div
                      className="st-cache-bar-fill"
                      style={{
                        width: `${Math.min(
                          100,
                          Math.max(
                            2,
                            Math.round(
                              (diagnostics.thumbCacheBytes /
                                Math.max(1, diagnostics.thumbCacheBudgetBytes)) *
                                100,
                            ),
                          ),
                        )}%`,
                      }}
                    />
                  </div>
                </div>

                <dl className="st-path-list">
                  <div>
                    <dt>Database File</dt>
                    <dd title={diagnostics.dbPath}>{diagnostics.dbPath}</dd>
                  </div>
                  <div>
                    <dt>Thumbnail Cache Directory</dt>
                    <dd title={diagnostics.thumbCachePath}>{diagnostics.thumbCachePath}</dd>
                  </div>
                </dl>
              </>
            ) : (
              <p className="st-card-sub">
                {diagLoading
                  ? "Reading local SQLite diagnostics..."
                  : "Diagnostics are available inside the desktop app."}
              </p>
            )}
          </section>

          <section className="st-card" aria-label="Storage maintenance and backup">
            <div>
              <h2 className="st-card-title">Maintenance &amp; Backup</h2>
              <p className="st-card-sub">
                Compact SQLite, reclaim thumbnail cache, or export your settings.
              </p>
            </div>

            <div className="st-maint-actions">
              <button
                type="button"
                className="st-maint-btn"
                onClick={() => void handleVacuumDatabase()}
                disabled={isScanning || maintBusy}
              >
                <ClockIcon size={15} />
                <span>Compact &amp; Verify Database (VACUUM)</span>
              </button>

              <button
                type="button"
                className="st-maint-btn"
                onClick={() => setConfirmClearThumbsOpen(true)}
                disabled={isScanning || maintBusy}
              >
                <FoldersIcon size={15} />
                <span>Clean Thumbnail Cache</span>
              </button>

              <button
                type="button"
                className="st-maint-btn"
                onClick={() => void handleOpenAppData()}
                disabled={maintBusy}
              >
                <MonitorIcon size={15} />
                <span>Open App Data Folder</span>
              </button>

              <button
                type="button"
                className="st-maint-btn"
                onClick={() => void handleExportSettingsBackup()}
                disabled={maintBusy}
              >
                <DownloadIcon size={15} />
                <span>Export Settings Backup (JSON)</span>
              </button>

              {maintNotice && (
                <p className="st-card-sub" role="status">
                  {maintNotice}
                </p>
              )}
            </div>
          </section>
        </div>
      )}

      {/* Performance Tab: Safety, Engine Specs & Shortcuts */}
      {activeTab === "performance" && (
        <div className="st-two-col">
          <section className="st-card">
            <div>
              <h2 className="st-card-title">Privacy &amp; Engine Architecture</h2>
              <p className="st-card-sub">
                Local-first architecture designed for large photo libraries on Windows, macOS, and Linux.
              </p>
            </div>
            <ul className="st-guarantee-list">
              <li>
                <CheckCircleIcon size={15} />
                <span>Strictly read-only — original photos are never modified or deleted.</span>
              </li>
              <li>
                <CheckCircleIcon size={15} />
                <span>100% offline — zero cloud uploads or telemetry.</span>
              </li>
              <li>
                <CheckCircleIcon size={15} />
                <span>WAL-mode SQLite index with batched writes and safe incremental sync.</span>
              </li>
            </ul>
            <dl className="st-about-meta">
              {ENGINE_SPECS.map((spec) => (
                <div key={spec.label}>
                  <dt>{spec.label}</dt>
                  <dd>{spec.value}</dd>
                </div>
              ))}
            </dl>
          </section>

          <section className="st-card">
            <div>
              <h2 className="st-card-title">Keyboard Shortcuts</h2>
              <p className="st-card-sub">Navigate quickly without leaving the keyboard.</p>
            </div>
            <div className="st-shortcuts">
              {SHORTCUTS.map((s) => (
                <div key={s.keys} className="st-shortcut-row">
                  <span className="st-shortcut-desc">
                    <CommandIcon size={13} />
                    {s.desc}
                  </span>
                  <kbd className="kbd-pill">{s.keys}</kbd>
                </div>
              ))}
            </div>
          </section>
        </div>
      )}

      {/* About Tab */}
      {activeTab === "about" && (
        <div className="st-about-layout">
          {/* Top Hero Card */}
          <section className="st-card st-about-hero" aria-label="Application overview">
            <div className="st-about-head">
              <div className="st-about-brand">
                <img
                  src="/logo.svg"
                  alt=""
                  className="st-about-logo"
                  aria-hidden="true"
                />
                <div>
                  <div className="st-about-title-row">
                    <h2 className="st-card-title">Photo Discovery</h2>
                    <StatusBadge tone="success">v0.1.0</StatusBadge>
                  </div>
                  <p className="st-card-sub">
                    Fast, local-first cross-platform photo catalog, metadata intelligence, and duplicate manager.
                  </p>
                </div>
              </div>
              <Button
                variant="secondary"
                size="sm"
                onClick={() => void handleCopyAboutSummary()}
              >
                {copiedDiag ? "Copied!" : "Copy System Info"}
              </Button>
            </div>

            <dl className="st-about-meta st-about-meta--3col">
              <div>
                <dt>Device Name</dt>
                <dd>{deviceProfile.displayName}</dd>
              </div>
              <div>
                <dt>Operating System</dt>
                <dd>{osLabel || "Desktop"}</dd>
              </div>
              <div>
                <dt>Profile Created</dt>
                <dd>{formatProfileDate(deviceProfile.createdAt)}</dd>
              </div>
              <div>
                <dt>Storage Mode</dt>
                <dd>
                  Local SQLite v{diagnostics?.schemaVersion ?? 9} (WAL) · Offline
                </dd>
              </div>
              <div>
                <dt>Supported Platforms</dt>
                <dd>Windows · macOS · Linux</dd>
              </div>
              <div>
                <dt>Indexed Catalog</dt>
                <dd>
                  {diagnostics
                    ? `${diagnostics.photoCount.toLocaleString()} photos · ${diagnostics.rootCount} ${diagnostics.rootCount === 1 ? "location" : "locations"}`
                    : "Ready"}
                </dd>
              </div>
            </dl>

            <div className="st-quick-links">
              <Button
                variant="secondary"
                size="sm"
                onClick={() => setActiveTab("storage")}
              >
                Storage &amp; Health
              </Button>
              {onNavigate && (
                <>
                  <Button variant="secondary" size="sm" onClick={() => onNavigate("folders")}>
                    Manage Folders
                  </Button>
                  <Button variant="secondary" size="sm" onClick={() => onNavigate("insights")}>
                    Metadata Insights
                  </Button>
                  <Button variant="secondary" size="sm" onClick={() => onNavigate("activity")}>
                    Scan Activity
                  </Button>
                </>
              )}
            </div>
          </section>

          {/* Bottom 2-Column Details */}
          <div className="st-two-col">
            {/* Core Capabilities */}
            <section className="st-card" aria-label="Key capabilities">
              <div>
                <h2 className="st-card-title">Core Capabilities</h2>
                <p className="st-card-sub">
                  Built for large local photo libraries with zero cloud dependency.
                </p>
              </div>
              <div className="st-highlight-grid">
                {ABOUT_HIGHLIGHTS.map((item) => (
                  <div key={item.title} className="st-highlight-item">
                    <strong>{item.title}</strong>
                    <p>{item.desc}</p>
                  </div>
                ))}
              </div>
            </section>

            {/* Technology Stack & Privacy */}
            <div className="st-about-side-stack">
              <section className="st-card" aria-label="Technology stack">
                <div>
                  <h2 className="st-card-title">Technology Stack</h2>
                  <p className="st-card-sub">
                    Native desktop architecture powered by Rust and React.
                  </p>
                </div>
                <div className="st-tech-list">
                  {TECH_STACK.map((row) => (
                    <div key={row.layer} className="st-tech-row">
                      <div>
                        <span className="st-tech-layer">{row.layer}</span>
                        <span className="st-tech-detail">{row.detail}</span>
                      </div>
                      <span className="st-format-pill">{row.tech}</span>
                    </div>
                  ))}
                </div>
              </section>

              <section className="st-card" aria-label="Privacy and safety pledge">
                <div>
                  <h2 className="st-card-title">Privacy &amp; Data Safety</h2>
                  <p className="st-card-sub">
                    Your photos never leave your computer.
                  </p>
                </div>
                <ul className="st-guarantee-list">
                  <li>
                    <CheckCircleIcon size={15} />
                    <span>Zero telemetry, zero accounts, and zero external network requests.</span>
                  </li>
                  <li>
                    <CheckCircleIcon size={15} />
                    <span>Read-only indexing — scanning never modifies your original photo files.</span>
                  </li>
                  <li>
                    <CheckCircleIcon size={15} />
                    <span>Recoverable OS Trash / Recycle Bin with last-copy duplicate protection.</span>
                  </li>
                </ul>
              </section>
            </div>
          </div>
        </div>
      )}

      <Dialog
        open={confirmSaveName !== null}
        onClose={() => setConfirmSaveName(null)}
        title="Are you sure you want to update the device name?"
        description={
          confirmSaveName
            ? `Change this device's display name from "${deviceProfile.displayName}" to "${confirmSaveName}"?`
            : undefined
        }
        footer={
          <>
            <Button variant="secondary" size="sm" onClick={() => setConfirmSaveName(null)}>
              Cancel
            </Button>
            <Button
              variant="primary"
              size="sm"
              onClick={() => {
                if (confirmSaveName) {
                  onUpdateDeviceName(confirmSaveName);
                }
                setConfirmSaveName(null);
                setEditingName(false);
              }}
            >
              Confirm Edit
            </Button>
          </>
        }
      />

      <Dialog
        open={confirmRemoveExclusion !== null}
        onClose={() => setConfirmRemoveExclusion(null)}
        title="Are you sure you want to delete this exclusion?"
        description={
          confirmRemoveExclusion
            ? `Remove "${confirmRemoveExclusion}" from custom excluded folders? Matching folders will be included in future scans.`
            : undefined
        }
        footer={
          <>
            <Button
              variant="secondary"
              size="sm"
              onClick={() => setConfirmRemoveExclusion(null)}
            >
              Cancel
            </Button>
            <Button
              variant="danger"
              size="sm"
              onClick={() => {
                if (confirmRemoveExclusion) {
                  onUpdateCustomExclusions(
                    customExclusions.filter((x) => x !== confirmRemoveExclusion),
                  );
                }
                setConfirmRemoveExclusion(null);
              }}
            >
              Confirm Delete
            </Button>
          </>
        }
      />

      <Dialog
        open={confirmClearThumbsOpen}
        onClose={() => setConfirmClearThumbsOpen(false)}
        title="Are you sure you want to delete cached thumbnails?"
        description="This clears all generated thumbnail files from the local cache. Thumbnails will be regenerated automatically as you browse. Original photos are never touched."
        footer={
          <>
            <Button
              variant="secondary"
              size="sm"
              onClick={() => setConfirmClearThumbsOpen(false)}
            >
              Cancel
            </Button>
            <Button
              variant="danger"
              size="sm"
              onClick={() => {
                setConfirmClearThumbsOpen(false);
                void handleClearThumbnails();
              }}
            >
              Confirm Delete
            </Button>
          </>
        }
      />

      <Dialog
        open={confirmResetOpen}
        onClose={() => setConfirmResetOpen(false)}
        title="Are you sure you want to reset preferences?"
        description="This restores theme, startup view, and custom folder exclusions to defaults. Your indexed photo library is not affected."
      >
        <div className="dialog-actions">
          <Button variant="secondary" onClick={() => setConfirmResetOpen(false)}>
            Cancel
          </Button>
          <Button
            variant="danger"
            onClick={() => {
              onResetPreferences();
              setConfirmResetOpen(false);
            }}
          >
            Reset Defaults
          </Button>
        </div>
      </Dialog>
    </div>
  );
}

export const SettingsPage = memo(SettingsPageInner);
