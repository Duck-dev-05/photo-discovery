import { useCallback, useEffect, useRef, useState } from "react";
import {
  EMPTY_LIBRARY_STATS,
  IDLE_SCAN_STATUS,
  addScanRoot,
  cancelScan,
  formatAppError,
  getAppSettings,
  getFormatBreakdown,
  getLibraryStats,
  getScanStatus,
  importDroppedPaths,
  isDriveRoot,
  isScanActive,
  listLocalDrives,
  listScanRoots,
  pauseScan,
  pickFolder,
  queueScanRoots,
  relocateScanRoot,
  removeScanRoot,
  resumeScan,
  setAppSetting,
  setCustomExclusions as syncCustomExclusions,
  startScan,
  subscribeDragDrop,
  subscribeScanEvents,
  toggleScanRoot,
  updateScanRootLabel,
} from "./api/tauri";
import type {
  ActiveScanContext,
  AppPreferences,
  DeviceProfile,
  FormatBreakdownItem,
  LibraryMetadataFilter,
  LibraryStats,
  LocalDrive,
  ManualScanMode,
  NavSection,
  ScanLogEntry,
  ScanRoot,
  ScanSetupMode,
  ScanStatusSnapshot,
  ThemePreference,
} from "./types";
import { Sidebar } from "./components/Sidebar";
import { ScanPopup } from "./components/ScanPopup";
import {
  CloseIcon,
  FoldersIcon,
  MonitorIcon,
  MoonIcon,
  PhotoLibraryIcon,
  SearchIcon,
  StarIcon,
  SunIcon,
} from "./components/Icons";
import { OverviewPage } from "./pages/OverviewPage";
import { PhotoLibraryPage } from "./pages/PhotoLibraryPage";
import { TimelinePage } from "./pages/TimelinePage";
import { DuplicatesPage } from "./pages/DuplicatesPage";
import { InsightsPage } from "./pages/InsightsPage";
import { FoldersPage } from "./pages/FoldersPage";
import { ActivityPage } from "./pages/ActivityPage";
import { SettingsPage } from "./pages/SettingsPage";
import "./App.css";

const PREFERENCES_STORAGE_KEY = "photo-discovery.preferences.v1";
const EXCLUSIONS_STORAGE_KEY = "photo-discovery.exclusions.v1";
const DEVICE_PROFILE_STORAGE_KEY = "photo-discovery.device-profile.v1";
const MAX_SCAN_LOGS = 150;
const PROGRESS_THROTTLE_MS = 150;

const DEFAULT_PREFERENCES: AppPreferences = {
  theme: "system",
  startupSection: "overview",
  confirmBeforeCancel: true,
  showDetailedPaths: true,
};

const THEME_CYCLE: ThemePreference[] = ["system", "light", "dark"];

function loadPreferences(): AppPreferences {
  try {
    const raw = window.localStorage.getItem(PREFERENCES_STORAGE_KEY);
    if (!raw) return DEFAULT_PREFERENCES;
    const parsed = JSON.parse(raw) as Partial<AppPreferences>;
    return {
      theme:
        parsed.theme === "light" ||
        parsed.theme === "dark" ||
        parsed.theme === "system"
          ? parsed.theme
          : DEFAULT_PREFERENCES.theme,
      startupSection:
        parsed.startupSection === "overview" ||
        parsed.startupSection === "library" ||
        parsed.startupSection === "timeline" ||
        parsed.startupSection === "duplicates" ||
        parsed.startupSection === "insights" ||
        parsed.startupSection === "folders" ||
        parsed.startupSection === "activity" ||
        parsed.startupSection === "settings"
          ? parsed.startupSection
          : DEFAULT_PREFERENCES.startupSection,
      confirmBeforeCancel:
        typeof parsed.confirmBeforeCancel === "boolean"
          ? parsed.confirmBeforeCancel
          : DEFAULT_PREFERENCES.confirmBeforeCancel,
      showDetailedPaths:
        typeof parsed.showDetailedPaths === "boolean"
          ? parsed.showDetailedPaths
          : DEFAULT_PREFERENCES.showDetailedPaths,
    };
  } catch {
    return DEFAULT_PREFERENCES;
  }
}

function loadCustomExclusions(): string[] {
  try {
    const raw = window.localStorage.getItem(EXCLUSIONS_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter(
      (item): item is string =>
        typeof item === "string" && item.trim().length > 0,
    );
  } catch {
    return [];
  }
}

function generateStableProfileId(): string {
  if (
    typeof crypto !== "undefined" &&
    typeof crypto.randomUUID === "function"
  ) {
    return crypto.randomUUID();
  }
  return `local-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
}

function loadDeviceProfile(): DeviceProfile {
  const fallback: DeviceProfile = {
    id: generateStableProfileId(),
    displayName: "This PC",
    createdAt: Math.floor(Date.now() / 1000),
  };
  try {
    const raw = window.localStorage.getItem(DEVICE_PROFILE_STORAGE_KEY);
    if (!raw) {
      window.localStorage.setItem(
        DEVICE_PROFILE_STORAGE_KEY,
        JSON.stringify(fallback),
      );
      return fallback;
    }
    const parsed = JSON.parse(raw) as Partial<DeviceProfile>;
    const normalized: DeviceProfile = {
      id:
        typeof parsed.id === "string" && parsed.id.trim().length > 0
          ? parsed.id
          : fallback.id,
      displayName:
        typeof parsed.displayName === "string" &&
        parsed.displayName.trim().length > 0
          ? parsed.displayName.trim()
          : fallback.displayName,
      createdAt:
        typeof parsed.createdAt === "number" &&
        Number.isFinite(parsed.createdAt) &&
        parsed.createdAt > 0
          ? parsed.createdAt
          : fallback.createdAt,
    };
    return normalized;
  } catch {
    return fallback;
  }
}

async function detectOperatingSystemLabel(): Promise<string | null> {
  if (typeof navigator === "undefined") return null;

  const navWithUAData = navigator as Navigator & {
    userAgentData?: {
      platform?: string;
      getHighEntropyValues?: (
        hints: string[],
      ) => Promise<{ platform?: string; platformVersion?: string }>;
    };
  };

  try {
    if (navWithUAData.userAgentData?.getHighEntropyValues) {
      const info = await navWithUAData.userAgentData.getHighEntropyValues([
        "platform",
        "platformVersion",
      ]);
      const platform = info.platform || navWithUAData.userAgentData.platform;
      if (platform === "Windows") {
        const major = Number.parseInt(
          (info.platformVersion || "").split(".")[0] || "",
          10,
        );
        if (Number.isFinite(major)) {
          if (major >= 13) return "Windows 11";
          if (major >= 1) return "Windows 10";
        }
        return "Windows";
      }
      if (platform) return platform;
    }
  } catch {
    // Fall back to userAgent string below
  }

  const ua = navigator.userAgent || "";
  if (ua.includes("Windows NT 6.1")) return "Windows 7";
  if (ua.includes("Windows NT 6.2") || ua.includes("Windows NT 6.3")) {
    return "Windows 8 / 8.1";
  }
  if (ua.includes("Windows")) return "Windows";
  if (ua.includes("Mac OS X")) return "macOS";
  if (ua.includes("Linux")) return "Linux";
  return null;
}

export function App() {
  const [preferences, setPreferences] =
    useState<AppPreferences>(loadPreferences);
  const [deviceProfile, setDeviceProfile] =
    useState<DeviceProfile>(loadDeviceProfile);
  const [osLabel, setOsLabel] = useState<string | null>(null);
  const [customExclusions, setCustomExclusions] =
    useState<string[]>(loadCustomExclusions);
  const [activeSection, setActiveSection] = useState<NavSection>(
    () => preferences.startupSection,
  );
  const [scanPopupOpen, setScanPopupOpen] = useState(false);
  const [scanSetupMode, setScanSetupMode] = useState<ScanSetupMode>("folders");
  const [activeScanContext, setActiveScanContext] =
    useState<ActiveScanContext | null>(null);
  const [selectedFolderRootId, setSelectedFolderRootId] = useState<
    number | null
  >(null);
  const [selectedPhotoId, setSelectedPhotoId] = useState<number | null>(null);
  const [selectedPhotoOpenLightbox, setSelectedPhotoOpenLightbox] =
    useState(false);
  const [selectedLibraryFilter, setSelectedLibraryFilter] = useState<
    string | null
  >(null);
  const [selectedMetadataFilter, setSelectedMetadataFilter] =
    useState<LibraryMetadataFilter | null>(null);
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);
  const [globalSearchQuery, setGlobalSearchQuery] = useState("");
  const [stats, setStats] = useState<LibraryStats>(EMPTY_LIBRARY_STATS);
  const [formatBreakdown, setFormatBreakdown] = useState<FormatBreakdownItem[]>(
    [],
  );
  const [scanRoots, setScanRoots] = useState<ScanRoot[]>([]);
  const [localDrives, setLocalDrives] = useState<LocalDrive[]>([]);
  const [scanStatus, setScanStatus] =
    useState<ScanStatusSnapshot>(IDLE_SCAN_STATUS);
  const [scanLogs, setScanLogs] = useState<ScanLogEntry[]>([]);
  const [rootError, setRootError] = useState<string | null>(null);
  const [syncNotice, setSyncNotice] = useState<string | null>(null);
  const [isStartingScan, setIsStartingScan] = useState(false);
  const [isCancelling, setIsCancelling] = useState(false);
  const [isDragOver, setIsDragOver] = useState(false);
  const [dragPathCount, setDragPathCount] = useState(0);
  const [libraryRefreshKey, setLibraryRefreshKey] = useState(0);
  const [favoriteToast, setFavoriteToast] = useState<{
    id: number;
    label: string;
    favorited: boolean;
  } | null>(null);
  const toastTimerRef = useRef<number | null>(null);

  const pendingProgressRef = useRef<ScanStatusSnapshot | null>(null);
  const progressTimerRef = useRef<number | null>(null);
  const lastProgressApplyRef = useRef<number>(0);

  const isScanning = isScanActive(scanStatus.state);

  const refreshWorkspaceData = useCallback(async () => {
    try {
      const [nextStats, nextFormats, nextRoots, nextScan, nextDrives] =
        await Promise.all([
          getLibraryStats(),
          getFormatBreakdown(),
          listScanRoots(),
          getScanStatus(),
          listLocalDrives(),
        ]);
      setStats(nextStats);
      setFormatBreakdown(nextFormats);
      setScanRoots(nextRoots);
      setScanStatus(nextScan);
      setLocalDrives(nextDrives);
    } catch (err) {
      console.error("Failed to load workspace data:", err);
      setRootError(formatAppError(err));
    }
  }, []);

  useEffect(() => {
    void refreshWorkspaceData();
  }, [refreshWorkspaceData]);

  // FUNC-005 & ARCH-001: Hydrate DeviceProfile, preferences, and custom
  // exclusions from SQLite `app_settings` (with one-time import from localStorage).
  useEffect(() => {
    let active = true;
    void getAppSettings()
      .then((settings) => {
        if (!active) return;

        if (settings.device_profile) {
          try {
            const parsed = JSON.parse(settings.device_profile) as Partial<DeviceProfile>;
            if (typeof parsed.id === "string" && typeof parsed.displayName === "string") {
              setDeviceProfile({
                id: parsed.id,
                displayName: parsed.displayName.trim() || "This PC",
                createdAt:
                  typeof parsed.createdAt === "number"
                    ? parsed.createdAt
                    : Math.floor(Date.now() / 1000),
              });
            }
          } catch {
            // Keep existing profile
          }
        } else {
          void setAppSetting("device_profile", JSON.stringify(loadDeviceProfile()));
        }

        if (settings.preferences) {
          try {
            const parsed = JSON.parse(settings.preferences) as Partial<AppPreferences>;
            setPreferences((prev) => ({
              theme:
                parsed.theme === "light" ||
                parsed.theme === "dark" ||
                parsed.theme === "system"
                  ? parsed.theme
                  : prev.theme,
              startupSection:
                parsed.startupSection === "overview" ||
                parsed.startupSection === "library" ||
                parsed.startupSection === "timeline" ||
                parsed.startupSection === "duplicates" ||
                parsed.startupSection === "insights" ||
                parsed.startupSection === "folders" ||
                parsed.startupSection === "activity" ||
                parsed.startupSection === "settings"
                  ? parsed.startupSection
                  : prev.startupSection,
              confirmBeforeCancel:
                typeof parsed.confirmBeforeCancel === "boolean"
                  ? parsed.confirmBeforeCancel
                  : prev.confirmBeforeCancel,
              showDetailedPaths:
                typeof parsed.showDetailedPaths === "boolean"
                  ? parsed.showDetailedPaths
                  : prev.showDetailedPaths,
            }));
          } catch {
            // Keep existing preferences
          }
        } else {
          void setAppSetting("preferences", JSON.stringify(loadPreferences()));
        }

        if (settings.custom_exclusions) {
          try {
            const parsed = JSON.parse(settings.custom_exclusions);
            if (Array.isArray(parsed)) {
              setCustomExclusions(parsed.filter((v): v is string => typeof v === "string"));
            }
          } catch {
            // Keep existing exclusions
          }
        }
      })
      .catch(() => {
        // Fallback to localStorage values when outside Tauri runtime
      });
    return () => {
      active = false;
    };
  }, []);

  useEffect(() => {
    let active = true;
    void detectOperatingSystemLabel().then((label) => {
      if (active) setOsLabel(label);
    });
    return () => {
      active = false;
    };
  }, []);

  const handleUpdateDeviceName = useCallback((nextName: string) => {
    const trimmed = nextName.trim();
    if (!trimmed) return;
    setDeviceProfile((prev) => {
      const updated: DeviceProfile = {
        ...prev,
        displayName: trimmed,
      };
      try {
        window.localStorage.setItem(
          DEVICE_PROFILE_STORAGE_KEY,
          JSON.stringify(updated),
        );
      } catch {
        // Ignore storage errors
      }
      void setAppSetting("device_profile", JSON.stringify(updated));
      return updated;
    });
  }, []);

  const handleOpenScanPopup = useCallback(() => {
    setScanPopupOpen(true);
  }, []);

  const handleCloseScanPopup = useCallback(() => {
    setScanPopupOpen(false);
  }, []);

  const handleDismissError = useCallback(() => {
    setRootError(null);
  }, []);

  const handleDismissNotice = useCallback(() => {
    setSyncNotice(null);
  }, []);

  // Throttled subscription to backend scan events for large-library responsiveness
  useEffect(() => {
    let disposed = false;
    let cleanup = () => {};

    const clearProgressTimer = () => {
      if (progressTimerRef.current !== null) {
        window.clearTimeout(progressTimerRef.current);
        progressTimerRef.current = null;
      }
      pendingProgressRef.current = null;
    };

    void subscribeScanEvents({
      onProgress: (snap) => {
        if (disposed) return;
        const now = performance.now();
        const elapsed = now - lastProgressApplyRef.current;

        if (elapsed >= PROGRESS_THROTTLE_MS) {
          clearProgressTimer();
          lastProgressApplyRef.current = now;
          setScanStatus(snap);
        } else {
          pendingProgressRef.current = snap;
          if (progressTimerRef.current === null) {
            progressTimerRef.current = window.setTimeout(() => {
              progressTimerRef.current = null;
              const latest = pendingProgressRef.current;
              pendingProgressRef.current = null;
              if (latest && !disposed) {
                lastProgressApplyRef.current = performance.now();
                setScanStatus(latest);
              }
            }, PROGRESS_THROTTLE_MS - elapsed);
          }
        }
      },
      onLog: (entry) => {
        if (disposed) return;
        setScanLogs((prev) => [entry, ...prev].slice(0, MAX_SCAN_LOGS));
      },
      onFinished: (snap) => {
        if (disposed) return;
        clearProgressTimer();
        lastProgressApplyRef.current = performance.now();
        setScanStatus(snap);
        setIsStartingScan(false);
        setIsCancelling(false);
        setSyncNotice(null);
        void refreshWorkspaceData();
      },
    }).then((fn) => {
      if (disposed) {
        fn();
      } else {
        cleanup = fn;
      }
    });

    return () => {
      disposed = true;
      clearProgressTimer();
      cleanup();
    };
  }, [refreshWorkspaceData]);

  // Smooth 1-second elapsed timer while scan is actively running
  useEffect(() => {
    if (scanStatus.state !== "preparing" && scanStatus.state !== "scanning") {
      return;
    }
    const id = window.setInterval(() => {
      setScanStatus((prev) =>
        prev.state === "preparing" || prev.state === "scanning"
          ? { ...prev, elapsedSec: prev.elapsedSec + 1 }
          : prev,
      );
    }, 1000);
    return () => window.clearInterval(id);
  }, [scanStatus.state]);

  const handleStartScan = useCallback(
    async (rootIds?: number[], scanMode: ManualScanMode = "quick") => {
      if (isStartingScan || isScanning) {
        setScanPopupOpen(true);
        return;
      }
      setRootError(null);
      setIsStartingScan(true);
      setIsCancelling(false);
      setScanLogs([]);

      const targetRoots =
        rootIds && rootIds.length > 0
          ? scanRoots.filter((r) => rootIds.includes(r.id))
          : scanRoots.filter((r) => r.enabled);
      const allDrives =
        targetRoots.length > 0 && targetRoots.every(isDriveRoot);
      setActiveScanContext({
        scanType: allDrives ? "drive" : "folder",
        locations: targetRoots.map((r) => r.label || r.path),
      });
      setScanPopupOpen(true);

      try {
        const snap = await startScan(rootIds, customExclusions, scanMode);
        setScanStatus(snap);
      } catch (err) {
        setRootError(formatAppError(err));
      } finally {
        setIsStartingScan(false);
      }
    },
    [customExclusions, isScanning, isStartingScan, scanRoots],
  );

  const handleScanDrives = useCallback(
    async (drives: LocalDrive[], scanMode: ManualScanMode = "quick") => {
      if (isStartingScan || isScanning || drives.length === 0) return;
      setRootError(null);
      setIsStartingScan(true);
      setIsCancelling(false);
      setScanLogs([]);
      setActiveScanContext({
        scanType: "drive",
        locations: drives.map((d) => d.label || d.path),
      });
      setScanPopupOpen(true);

      try {
        const currentRoots = await listScanRoots();
        const existingIds: number[] = [];
        let addedAny = false;

        for (const drive of drives) {
          const existing = currentRoots.find(
            (r) => r.path.toLowerCase() === drive.path.toLowerCase(),
          );
          if (existing) {
            if (!existing.enabled) {
              await toggleScanRoot(existing.id, true);
            }
            existingIds.push(existing.id);
          } else {
            // Adding a new drive automatically starts its initial scan in the backend
            await addScanRoot(drive.path, drive.label);
            addedAny = true;
          }
        }

        await refreshWorkspaceData();
        if (addedAny) {
          setSyncNotice(
            "Location added. Photo Discovery is discovering your photos.",
          );
          // FUNC-007: Enqueue already-registered selected drives so they are
          // scanned sequentially after the newly added drive's initial scan.
          if (existingIds.length > 0) {
            await queueScanRoots(existingIds);
          }
        } else if (existingIds.length > 0) {
          const snap = await startScan(existingIds, customExclusions, scanMode);
          setScanStatus(snap);
        }
      } catch (err) {
        setRootError(formatAppError(err));
      } finally {
        setIsStartingScan(false);
      }
    },
    [customExclusions, isScanning, isStartingScan, refreshWorkspaceData],
  );

  const handlePauseScan = useCallback(async () => {
    try {
      setScanStatus(await pauseScan());
    } catch (err) {
      setRootError(formatAppError(err));
    }
  }, []);

  const handleResumeScan = useCallback(async () => {
    try {
      setScanStatus(await resumeScan());
    } catch (err) {
      setRootError(formatAppError(err));
    }
  }, []);

  const handleCancelScan = useCallback(async () => {
    setIsCancelling(true);
    try {
      const snap = await cancelScan();
      setScanStatus(snap);
      if (
        snap.state !== "preparing" &&
        snap.state !== "scanning" &&
        snap.state !== "paused"
      ) {
        setIsCancelling(false);
      }
    } catch (err) {
      setIsCancelling(false);
      setRootError(formatAppError(err));
    }
  }, []);

  const handleAddFolder = useCallback(async () => {
    setRootError(null);
    try {
      const selected = await pickFolder();
      if (!selected) return;
      const added = await addScanRoot(selected);
      setActiveScanContext({
        scanType: isDriveRoot(added) ? "drive" : "folder",
        locations: [added.label || added.path],
      });
      setSyncNotice(
        "Location added. Photo Discovery is discovering your photos.",
      );
      setScanPopupOpen(true);
      await refreshWorkspaceData();
    } catch (err) {
      setRootError(formatAppError(err));
    }
  }, [refreshWorkspaceData]);

  const handleDropPaths = useCallback(
    async (paths: string[]) => {
      if (paths.length === 0) return;
      setRootError(null);
      try {
        const res = await importDroppedPaths(paths);
        await refreshWorkspaceData();

        const parts: string[] = [];
        if (res.addedRoots.length > 0) {
          parts.push(
            `Added ${res.addedRoots.length} folder${res.addedRoots.length > 1 ? "s" : ""} for scanning`,
          );
        }
        if (res.alreadyMonitoredRoots.length > 0) {
          parts.push(
            `Queued ${res.alreadyMonitoredRoots.length} monitored folder${res.alreadyMonitoredRoots.length > 1 ? "s" : ""} for rescan`,
          );
        }
        if (res.indexedPhotos > 0) {
          parts.push(
            `Indexed ${res.indexedPhotos} image${res.indexedPhotos > 1 ? "s" : ""}`,
          );
        }
        if (res.unsupportedCount > 0) {
          parts.push(
            `Skipped ${res.unsupportedCount} unsupported file${res.unsupportedCount > 1 ? "s" : ""}`,
          );
        }

        if (parts.length > 0) {
          setSyncNotice(`${parts.join(" · ")}.`);
        }
        if (res.warnings.length > 0) {
          setRootError(res.warnings[0]);
        }

        if (res.indexedPhotos > 0) {
          setLibraryRefreshKey((k) => k + 1);
          if (res.addedRoots.length === 0) {
            if (res.firstPhotoId !== null && res.indexedPhotos === 1) {
              setSelectedPhotoId(res.firstPhotoId);
            }
            setActiveSection("library");
          }
        }

        if (res.addedRoots.length > 0) {
          setActiveScanContext({
            scanType: res.addedRoots.every(isDriveRoot) ? "drive" : "folder",
            locations: res.addedRoots.map((r) => r.label || r.path),
          });
          setScanPopupOpen(true);
        } else if (res.alreadyMonitoredRoots.length > 0 && res.indexedPhotos === 0) {
          if (res.firstRootId !== null) {
            setSelectedFolderRootId(res.firstRootId);
          }
          setActiveSection("folders");
        }
      } catch (err) {
        setRootError(formatAppError(err));
      }
    },
    [refreshWorkspaceData],
  );

  // Native OS Drag & Drop for both folders and individual image files
  useEffect(() => {
    let disposed = false;
    let cleanup = () => {};

    void subscribeDragDrop({
      onEnter: (paths) => {
        if (disposed) return;
        setDragPathCount(paths.length);
        setIsDragOver(true);
      },
      onOver: () => {
        if (disposed) return;
        setIsDragOver(true);
      },
      onLeave: () => {
        if (disposed) return;
        setIsDragOver(false);
        setDragPathCount(0);
      },
      onDrop: (paths) => {
        if (disposed) return;
        setIsDragOver(false);
        setDragPathCount(0);
        void handleDropPaths(paths);
      },
    }).then((fn) => {
      if (disposed) {
        fn();
      } else {
        cleanup = fn;
      }
    });

    return () => {
      disposed = true;
      cleanup();
    };
  }, [handleDropPaths]);

  const handleToggleRoot = useCallback(async (id: number, enabled: boolean) => {
    setRootError(null);
    try {
      const updated = await toggleScanRoot(id, enabled);
      setScanRoots((prev) => prev.map((r) => (r.id === id ? updated : r)));
    } catch (err) {
      setRootError(formatAppError(err));
    }
  }, []);

  const handleRenameRoot = useCallback(async (id: number, label: string) => {
    setRootError(null);
    try {
      const updated = await updateScanRootLabel(id, label);
      setScanRoots((prev) => prev.map((r) => (r.id === id ? updated : r)));
      setSyncNotice(`Updated folder label to "${updated.label}".`);
    } catch (err) {
      setRootError(formatAppError(err));
    }
  }, []);

  const handleRemoveRoot = useCallback(
    async (id: number) => {
      setRootError(null);
      try {
        await removeScanRoot(id);
        await refreshWorkspaceData();
      } catch (err) {
        setRootError(formatAppError(err));
      }
    },
    [refreshWorkspaceData],
  );

  const handleOpenScanWithMode = useCallback((mode: ScanSetupMode) => {
    setScanSetupMode(mode);
    setScanPopupOpen(true);
  }, []);

  const handleBrowseFolder = useCallback((rootId: number) => {
    setSelectedFolderRootId(rootId);
    setActiveSection("folders");
  }, []);

  const handleOpenPhoto = useCallback(
    (photoId: number, openDetailsImmediately = false) => {
      setSelectedLibraryFilter(null);
      setSelectedMetadataFilter(null);
      setSelectedPhotoId(photoId);
      setSelectedPhotoOpenLightbox(openDetailsImmediately);
      setActiveSection("library");
    },
    [],
  );

  const handleOpenLibraryFilter = useCallback((filter: string) => {
    setSelectedMetadataFilter(null);
    setSelectedLibraryFilter(filter);
    setActiveSection("library");
  }, []);

  const handleFavoriteChanged = useCallback(
    (label: string, favorited: boolean) => {
      setLibraryRefreshKey((k) => k + 1);
      if (toastTimerRef.current !== null) {
        window.clearTimeout(toastTimerRef.current);
      }
      setFavoriteToast({ id: Date.now(), label, favorited });
      toastTimerRef.current = window.setTimeout(() => {
        toastTimerRef.current = null;
        setFavoriteToast(null);
      }, 4500);
    },
    [],
  );

  useEffect(() => {
    return () => {
      if (toastTimerRef.current !== null) {
        window.clearTimeout(toastTimerRef.current);
      }
    };
  }, []);

  const handleOpenMetadataFilter = useCallback(
    (metaFilter: LibraryMetadataFilter) => {
      setSelectedLibraryFilter(null);
      setSelectedMetadataFilter(metaFilter);
      setActiveSection("library");
    },
    [],
  );

  const handleLocateMissingFolder = useCallback(
    async (targetRootId?: number) => {
      setRootError(null);
      const missing =
        typeof targetRootId === "number"
          ? scanRoots.find((r) => r.id === targetRootId)
          : scanRoots.find((r) => !r.available);
      if (!missing) {
        await handleAddFolder();
        return;
      }
      try {
        const selected = await pickFolder();
        if (!selected) return;
        const relocated = await relocateScanRoot(missing.id, selected);
        setSyncNotice(
          `Relocated "${relocated.label}" and preserved your indexed photos and favorites.`,
        );
        await refreshWorkspaceData();
      } catch (err) {
        setRootError(formatAppError(err));
      }
    },
    [handleAddFolder, refreshWorkspaceData, scanRoots],
  );

  const handleRetryError = useCallback(
    async (rootIds?: number[]) => {
      setRootError(null);
      await refreshWorkspaceData();
      if (rootIds && rootIds.length > 0) {
        await handleStartScan(rootIds);
      } else {
        await handleStartScan();
      }
    },
    [handleStartScan, refreshWorkspaceData],
  );

  useEffect(() => {
    document.documentElement.dataset.theme = preferences.theme;
    try {
      window.localStorage.setItem(
        PREFERENCES_STORAGE_KEY,
        JSON.stringify(preferences),
      );
    } catch {
      // Ignore storage quota or private mode errors
    }
    void setAppSetting("preferences", JSON.stringify(preferences));
  }, [preferences]);

  useEffect(() => {
    try {
      window.localStorage.setItem(
        EXCLUSIONS_STORAGE_KEY,
        JSON.stringify(customExclusions),
      );
    } catch {
      // Ignore storage errors
    }
    void syncCustomExclusions(customExclusions);
  }, [customExclusions]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.altKey && !event.ctrlKey && !event.metaKey) {
        const map: Record<string, NavSection> = {
          "1": "overview",
          "2": "library",
          "3": "timeline",
          "4": "duplicates",
          "5": "insights",
          "6": "folders",
          "7": "activity",
          "8": "settings",
        };
        const target = map[event.key];
        if (target) {
          event.preventDefault();
          setActiveSection(target);
        }
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  const handleUpdatePreferences = useCallback(
    (patch: Partial<AppPreferences>) => {
      setPreferences((current) => ({ ...current, ...patch }));
    },
    [],
  );

  const handleResetPreferences = useCallback(() => {
    setPreferences(DEFAULT_PREFERENCES);
    setCustomExclusions([]);
  }, []);

  const handleCycleTheme = () => {
    const idx = THEME_CYCLE.indexOf(preferences.theme);
    const next = THEME_CYCLE[(idx + 1) % THEME_CYCLE.length];
    handleUpdatePreferences({ theme: next });
  };

  const themeLabel =
    preferences.theme.charAt(0).toUpperCase() + preferences.theme.slice(1);

  return (
    <div
      className={`app-frame ${sidebarCollapsed ? "app-frame--collapsed" : ""}`}
    >
      <div className="app-body">
        <Sidebar
          activeSection={activeSection}
          collapsed={sidebarCollapsed}
          stats={stats}
          scanStatus={scanStatus}
          isCancelling={isCancelling}
          onSelectSection={setActiveSection}
          onOpenScanPopup={handleOpenScanPopup}
          onToggleCollapse={() => setSidebarCollapsed((c) => !c)}
        />

        <div className="workspace-shell">
          <header className="workspace-topbar" aria-label="Workspace controls">
            <form
              className="topbar-search"
              role="search"
              onSubmit={(e) => {
                e.preventDefault();
                if (activeSection !== "library") {
                  setActiveSection("library");
                }
              }}
            >
              <SearchIcon size={14} className="topbar-search-icon" />
              <input
                type="text"
                className="topbar-search-input"
                value={globalSearchQuery}
                onChange={(e) => {
                  const next = e.target.value;
                  setGlobalSearchQuery(next);
                  if (next.trim() && activeSection !== "library") {
                    setActiveSection("library");
                  }
                }}
                placeholder="Search name, folder, camera, lens, software, date, format, HDR, or metadata..."
                aria-label="Search photos"
              />
              {globalSearchQuery && (
                <button
                  type="button"
                  className="topbar-search-clear"
                  onClick={() => setGlobalSearchQuery("")}
                  aria-label="Clear search"
                >
                  <CloseIcon size={12} />
                </button>
              )}
            </form>

            <div className="topbar-actions">
              <button
                type="button"
                className="icon-btn icon-btn--bordered"
                onClick={handleCycleTheme}
                title={`Theme: ${themeLabel} (click to switch)`}
                aria-label={`Switch theme (current: ${themeLabel})`}
              >
                {preferences.theme === "light" ? (
                  <SunIcon size={14} />
                ) : preferences.theme === "dark" ? (
                  <MoonIcon size={14} />
                ) : (
                  <MonitorIcon size={14} />
                )}
              </button>
              <button
                type="button"
                className="topbar-scan-btn"
                onClick={handleOpenScanPopup}
              >
                <span>{isScanning ? "Scanning..." : "Scan Photos"}</span>
                <span aria-hidden="true">▸</span>
              </button>
            </div>
          </header>

          <main className="main-viewport" key={activeSection}>
            {activeSection === "overview" && (
              <OverviewPage
                stats={stats}
                formatBreakdown={formatBreakdown}
                scanRoots={scanRoots}
                scanStatus={scanStatus}
                isCancelling={isCancelling}
                confirmBeforeCancel={preferences.confirmBeforeCancel}
                deviceProfile={deviceProfile}
                osLabel={osLabel}
                syncNotice={syncNotice}
                onDismissNotice={handleDismissNotice}
                rootError={rootError}
                onDismissError={handleDismissError}
                onAddFolder={handleAddFolder}
                onStartScan={handleStartScan}
                onPauseScan={handlePauseScan}
                onResumeScan={handleResumeScan}
                onCancelScan={handleCancelScan}
                onLocateFolder={handleLocateMissingFolder}
                onRetryScan={handleRetryError}
                onBrowseFolder={handleBrowseFolder}
                onOpenPhoto={(id) => handleOpenPhoto(id, true)}
                onOpenLibraryFilter={handleOpenLibraryFilter}
                onOpenScanPopup={handleOpenScanPopup}
                onOpenScanMode={handleOpenScanWithMode}
                onNavigate={setActiveSection}
              />
            )}
            {activeSection === "library" && (
              <PhotoLibraryPage
                isScanning={isScanning}
                refreshKey={libraryRefreshKey}
                formatBreakdown={formatBreakdown}
                searchQuery={globalSearchQuery}
                onSearchQueryChange={setGlobalSearchQuery}
                initialPhotoId={selectedPhotoId}
                initialOpenLightbox={selectedPhotoOpenLightbox}
                initialFilter={selectedLibraryFilter}
                initialMetadataFilter={selectedMetadataFilter}
                onConsumeInitialPhoto={() => {
                  setSelectedPhotoId(null);
                  setSelectedPhotoOpenLightbox(false);
                }}
                onConsumeInitialFilter={() => setSelectedLibraryFilter(null)}
                onConsumeInitialMetadataFilter={() =>
                  setSelectedMetadataFilter(null)
                }
                onFavoriteChanged={handleFavoriteChanged}
                onLibraryChanged={() => {
                  setLibraryRefreshKey((k) => k + 1);
                  void refreshWorkspaceData();
                }}
                onOpenScanPopup={handleOpenScanPopup}
                onNavigate={setActiveSection}
              />
            )}
            {activeSection === "timeline" && (
              <TimelinePage
                refreshKey={libraryRefreshKey}
                onOpenMetadataFilter={handleOpenMetadataFilter}
                onOpenPhoto={handleOpenPhoto}
                onOpenScanPopup={handleOpenScanPopup}
                onNavigate={setActiveSection}
              />
            )}
            {activeSection === "duplicates" && (
              <DuplicatesPage
                isScanning={isScanning}
                refreshKey={libraryRefreshKey}
                onOpenPhoto={handleOpenPhoto}
                onOpenScanPopup={handleOpenScanPopup}
                onLibraryChanged={() => {
                  setLibraryRefreshKey((k) => k + 1);
                  void refreshWorkspaceData();
                }}
                onFavoriteChanged={handleFavoriteChanged}
                onNavigate={setActiveSection}
              />
            )}
            {activeSection === "insights" && (
              <InsightsPage
                isScanning={isScanning}
                refreshKey={libraryRefreshKey}
                onOpenMetadataFilter={handleOpenMetadataFilter}
                onOpenLibraryFilter={handleOpenLibraryFilter}
                onStartDeepScan={(rootIds) =>
                  void handleStartScan(rootIds, "deep")
                }
                onOpenScanPopup={handleOpenScanPopup}
                onNavigate={setActiveSection}
              />
            )}
            {activeSection === "folders" && (
              <FoldersPage
                scanRoots={scanRoots}
                initialRootId={selectedFolderRootId}
                isScanning={isScanning}
                rootError={rootError}
                onDismissError={handleDismissError}
                onAddFolder={handleAddFolder}
                onLocateRoot={(id) => void handleLocateMissingFolder(id)}
                onRenameRoot={(id, label) => void handleRenameRoot(id, label)}
                onToggleRoot={handleToggleRoot}
                onRemoveRoot={handleRemoveRoot}
                onStartScan={(rootIds, mode) =>
                  void handleStartScan(rootIds, mode)
                }
                onOpenInLibrary={handleOpenMetadataFilter}
                onOpenPhoto={handleOpenPhoto}
                onOpenScanPopup={handleOpenScanPopup}
                onNavigate={setActiveSection}
              />
            )}
            {activeSection === "activity" && (
              <ActivityPage
                scanStatus={scanStatus}
                scanLogs={scanLogs}
                isCancelling={isCancelling}
                lastScanAt={stats.lastScanAt}
                totalBytes={stats.totalBytes}
                photoCount={stats.photoCount}
                onPauseScan={handlePauseScan}
                onResumeScan={handleResumeScan}
                onCancelScan={handleCancelScan}
                onOpenScanPopup={handleOpenScanPopup}
                onNavigate={setActiveSection}
              />
            )}
            {activeSection === "settings" && (
              <SettingsPage
                deviceProfile={deviceProfile}
                osLabel={osLabel}
                isScanning={isScanning}
                onUpdateDeviceName={handleUpdateDeviceName}
                preferences={preferences}
                customExclusions={customExclusions}
                onUpdatePreferences={handleUpdatePreferences}
                onUpdateCustomExclusions={setCustomExclusions}
                onResetPreferences={handleResetPreferences}
                onNavigate={setActiveSection}
              />
            )}
          </main>
        </div>
      </div>

      <ScanPopup
        open={scanPopupOpen}
        onClose={handleCloseScanPopup}
        scanRoots={scanRoots}
        localDrives={localDrives}
        scanStatus={scanStatus}
        scanLogs={scanLogs}
        activeScanContext={activeScanContext}
        setupMode={scanSetupMode}
        onChangeSetupMode={setScanSetupMode}
        isStartingScan={isStartingScan}
        isCancelling={isCancelling}
        rootError={rootError}
        onDismissError={handleDismissError}
        onAddFolder={handleAddFolder}
        onToggleRoot={handleToggleRoot}
        onRemoveRoot={handleRemoveRoot}
        onStartScan={handleStartScan}
        onScanDrives={handleScanDrives}
        onRefreshDrives={refreshWorkspaceData}
        onPauseScan={handlePauseScan}
        onResumeScan={handleResumeScan}
        onCancelScan={handleCancelScan}
        showDetailedPaths={preferences.showDetailedPaths}
        confirmBeforeCancel={preferences.confirmBeforeCancel}
        onNavigate={setActiveSection}
      />

      {favoriteToast && (
        <div
          key={favoriteToast.id}
          className={`app-toast ${
            favoriteToast.favorited ? "app-toast--fav" : ""
          }`.trim()}
          role="status"
          aria-live="polite"
        >
          <span className="app-toast-icon" aria-hidden="true">
            <StarIcon size={16} filled={favoriteToast.favorited} />
          </span>
          <div className="app-toast-copy">
            <strong>
              {favoriteToast.favorited
                ? "Added to Favorites"
                : "Removed from Favorites"}
            </strong>
            <span>
              {favoriteToast.favorited
                ? `"${favoriteToast.label}" is now saved in your Favorites page.`
                : `"${favoriteToast.label}" was removed from Favorites.`}
            </span>
          </div>
          {favoriteToast.favorited && (
            <button
              type="button"
              className="app-toast-action"
              onClick={() => {
                handleOpenLibraryFilter("favorites");
                setFavoriteToast(null);
              }}
            >
              View Favorites
            </button>
          )}
          <button
            type="button"
            className="icon-btn"
            aria-label="Dismiss notification"
            onClick={() => setFavoriteToast(null)}
          >
            <CloseIcon size={14} />
          </button>
        </div>
      )}

      {isDragOver && (
        <div
          className="drop-overlay"
          role="dialog"
          aria-modal="false"
          aria-label="Drop folders or images"
        >
          <div className="drop-overlay-card">
            <div className="drop-overlay-icons" aria-hidden="true">
              <FoldersIcon size={28} />
              <PhotoLibraryIcon size={28} />
            </div>
            <h2>
              Drop {dragPathCount > 1 ? `${dragPathCount} items` : "folders or images"} to add
            </h2>
            <p>
              Folders are scanned recursively; individual images are indexed immediately.
              Original files stay untouched in read-only mode.
            </p>
          </div>
        </div>
      )}
    </div>
  );
}

export default App;
