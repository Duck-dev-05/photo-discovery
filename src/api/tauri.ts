import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import type {
  ActivityEvent,
  AppError,
  BulkFileOpResult,
  BulkRecycleResult,
  CatalogExportRow,
  DropImportResult,
  DuplicateGroupsResponse,
  FolderEntry,
  FormatBreakdownItem,
  LibraryFilterCounts,
  LibraryStats,
  LocalDrive,
  ManualScanMode,
  MetadataInsightsResponse,
  PhotoPageResponse,
  RecycleDuplicateResult,
  ReextractMetadataResult,
  RenamePhotoResult,
  RichPhotoMetadata,
  ScanLogEntry,
  ScanMode,
  ScanRoot,
  ScanSessionRecord,
  ScanStatusSnapshot,
  ScanVisualState,
  TimelineOverviewResponse,
} from "../types";

export const EMPTY_FILTER_COUNTS: LibraryFilterCounts = {
  all: 0,
  favorites: 0,
  raw: 0,
  jpeg: 0,
  heic: 0,
  png: 0,
  webp: 0,
  other: 0,
  duplicates: 0,
  duplicateGroups: 0,
};

function protocolOrigin(): string {
  if (
    typeof navigator !== "undefined" &&
    navigator.userAgent.toLowerCase().includes("windows")
  ) {
    return "http://picturescan.localhost";
  }
  return "picturescan://localhost";
}

export function photoThumbUrl(photoId: number): string {
  return `${protocolOrigin()}/thumb/${photoId}`;
}

export function photoFullUrl(photoId: number): string {
  return `${protocolOrigin()}/photo/${photoId}`;
}

export const EMPTY_LIBRARY_STATS: LibraryStats = {
  photoCount: 0,
  folderCount: 0,
  totalBytes: 0,
  duplicateCount: 0,
  recoverableBytes: 0,
  lastScanAt: null,
};

export const IDLE_SCAN_STATUS: ScanStatusSnapshot = {
  state: "not-started",
  scanMode: "quick",
  sessionId: null,
  progressPercent: 0,
  phaseIndex: -1,
  currentPath: null,
  itemsInspected: 0,
  photosIndexed: 0,
  imagesInserted: 0,
  imagesUpdated: 0,
  imagesMissing: 0,
  unchangedSkipped: 0,
  filesVerified: 0,
  filesRehashed: 0,
  metadataUpdated: 0,
  reconciliationState: "pending",
  foldersVisited: 0,
  directoriesSkipped: 0,
  errorCount: 0,
  elapsedSec: 0,
  error: null,
};

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export function getPlatformLabels(): { fileManager: string; trash: string } {
  const ua = typeof navigator !== "undefined" ? navigator.userAgent : "";
  if (ua.includes("Mac OS X") || ua.includes("Macintosh")) {
    return { fileManager: "Finder", trash: "Trash" };
  }
  if (ua.includes("Linux") && !ua.includes("Windows")) {
    return { fileManager: "File Manager", trash: "Trash" };
  }
  return { fileManager: "Explorer", trash: "Recycle Bin" };
}

export function formatAppError(err: unknown): string {
  if (typeof err === "string") return err;
  if (err && typeof err === "object") {
    const maybe = err as Partial<AppError>;
    if (typeof maybe.message === "string" && maybe.message.length > 0) {
      return maybe.message;
    }
  }
  if (err instanceof Error) return err.message;
  return "An unexpected error occurred.";
}

export function formatBytes(bytes: number): string {
  if (bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  const idx = Math.min(
    units.length - 1,
    Math.floor(Math.log(bytes) / Math.log(1024)),
  );
  const val = bytes / 1024 ** idx;
  return `${val >= 10 || idx === 0 ? val.toFixed(0) : val.toFixed(1)} ${units[idx]}`;
}

export function isDriveRoot(root: Pick<ScanRoot, "rootType" | "path">): boolean {
  return root.rootType === "drive" || /^[A-Za-z]:\\?$/.test(root.path);
}

export function isScanActive(state: ScanVisualState): boolean {
  return state === "preparing" || state === "scanning" || state === "paused";
}

export function formatRecentTimestamp(
  timestamp: number | null,
  fallback = "Not available",
): string {
  if (!timestamp) return fallback;
  const date = new Date(timestamp * 1000);
  const now = new Date();
  const isToday =
    date.getFullYear() === now.getFullYear() &&
    date.getMonth() === now.getMonth() &&
    date.getDate() === now.getDate();

  const timeStr = date.toLocaleTimeString([], {
    hour: "numeric",
    minute: "2-digit",
  });
  if (isToday) {
    return `Today, ${timeStr}`;
  }
  return `${date.toLocaleDateString([], {
    month: "short",
    day: "numeric",
    year: date.getFullYear() !== now.getFullYear() ? "numeric" : undefined,
  })}, ${timeStr}`;
}

export async function getLibraryStats(): Promise<LibraryStats> {
  if (!isTauriRuntime()) {
    return EMPTY_LIBRARY_STATS;
  }
  return invoke<LibraryStats>("get_library_stats");
}

export async function listActivityEvents(limit = 20): Promise<ActivityEvent[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<ActivityEvent[]>("list_activity_events", { limit });
}

export async function listScanSessions(
  offset = 0,
  limit = 50,
): Promise<ScanSessionRecord[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<ScanSessionRecord[]>("list_scan_sessions", { offset, limit });
}

export async function pickFolder(): Promise<string | null> {
  if (!isTauriRuntime()) {
    throw new Error("Folder picker is only available inside the Tauri desktop app.");
  }
  return invoke<string | null>("pick_folder");
}

export async function saveExportFile(params: {
  defaultName: string;
  filterName: string;
  extension: string;
  bytes: Uint8Array;
  mimeType: string;
}): Promise<string | null> {
  if (isTauriRuntime()) {
    return invoke<string | null>("save_export_file", {
      defaultName: params.defaultName,
      filterName: params.filterName,
      extension: params.extension,
      bytes: Array.from(params.bytes),
    });
  }

  const copy = new Uint8Array(params.bytes);
  const blob = new Blob([copy.buffer], { type: params.mimeType });
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = params.defaultName;
  document.body.appendChild(anchor);
  anchor.click();
  anchor.remove();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
  return params.defaultName;
}

export async function listLocalDrives(): Promise<LocalDrive[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<LocalDrive[]>("list_local_drives");
}

export async function listScanRoots(): Promise<ScanRoot[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<ScanRoot[]>("list_scan_roots");
}

export async function addScanRoot(
  path: string,
  label?: string,
): Promise<ScanRoot> {
  if (!isTauriRuntime()) {
    throw new Error("Adding scan roots is only available inside the Tauri desktop app.");
  }
  return invoke<ScanRoot>("add_scan_root", {
    path,
    label: label ?? null,
  });
}

export async function toggleScanRoot(
  id: number,
  enabled: boolean,
): Promise<ScanRoot> {
  if (!isTauriRuntime()) {
    throw new Error("Updating scan roots is only available inside the Tauri desktop app.");
  }
  return invoke<ScanRoot>("toggle_scan_root", { id, enabled });
}

export async function updateScanRootLabel(
  id: number,
  label: string,
): Promise<ScanRoot> {
  if (!isTauriRuntime()) {
    throw new Error("Updating scan roots is only available inside the Tauri desktop app.");
  }
  return invoke<ScanRoot>("update_scan_root_label", { id, label });
}

export async function removeScanRoot(id: number): Promise<void> {
  if (!isTauriRuntime()) {
    throw new Error("Removing scan roots is only available inside the Tauri desktop app.");
  }
  return invoke<void>("remove_scan_root", { id });
}

export async function setCustomExclusions(exclusions: string[]): Promise<void> {
  if (!isTauriRuntime()) return;
  return invoke<void>("set_custom_exclusions", { exclusions });
}

export async function listFolders(
  rootId: number,
  parentId?: number | null,
): Promise<FolderEntry[]> {
  if (!isTauriRuntime()) return [];
  return invoke<FolderEntry[]>("list_folders", {
    rootId,
    parentId: parentId ?? null,
  });
}

export async function relocateScanRoot(
  id: number,
  newPath: string,
): Promise<ScanRoot> {
  if (!isTauriRuntime()) {
    throw new Error("Relocating scan roots is only available inside the Tauri desktop app.");
  }
  return invoke<ScanRoot>("relocate_scan_root", { id, newPath });
}

export async function getAppSettings(): Promise<Record<string, string>> {
  if (!isTauriRuntime()) return {};
  return invoke<Record<string, string>>("get_app_settings");
}

export async function setAppSetting(key: string, value: string): Promise<void> {
  if (!isTauriRuntime()) return;
  return invoke<void>("set_app_setting", { key, value });
}

export async function clearThumbnailCache(): Promise<number> {
  if (!isTauriRuntime()) return 0;
  return invoke<number>("clear_thumbnail_cache");
}

export interface StorageDiagnostics {
  dbPath: string;
  dbSizeBytes: number;
  thumbCachePath: string;
  thumbCacheFiles: number;
  thumbCacheBytes: number;
  thumbCacheBudgetBytes: number;
  schemaVersion: number;
  integrityOk: boolean;
  photoCount: number;
  folderCount: number;
  rootCount: number;
  sessionCount: number;
}

export async function getStorageDiagnostics(): Promise<StorageDiagnostics | null> {
  if (!isTauriRuntime()) return null;
  return invoke<StorageDiagnostics>("get_storage_diagnostics");
}

export async function openAppDataFolder(): Promise<void> {
  if (!isTauriRuntime()) {
    throw new Error("Opening app data folder is only available inside the Tauri desktop app.");
  }
  return invoke<void>("open_app_data_folder");
}

export async function vacuumDatabase(): Promise<void> {
  if (!isTauriRuntime()) return;
  return invoke<void>("vacuum_database");
}

export async function queueScanRoots(rootIds: number[]): Promise<void> {
  if (!isTauriRuntime() || rootIds.length === 0) return;
  return invoke<void>("queue_scan_roots", { rootIds });
 }

export async function startScan(
  rootIds?: number[],
  customExclusions?: string[],
  scanMode?: ManualScanMode | ScanMode,
): Promise<ScanStatusSnapshot> {
  if (!isTauriRuntime()) {
    throw new Error("Scanning is only available inside the Tauri desktop app.");
  }
  return invoke<ScanStatusSnapshot>("start_scan", {
    rootIds: rootIds ?? null,
    customExclusions: customExclusions ?? null,
    scanMode: scanMode ?? null,
  });
}

export async function pauseScan(): Promise<ScanStatusSnapshot> {
  if (!isTauriRuntime()) return IDLE_SCAN_STATUS;
  return invoke<ScanStatusSnapshot>("pause_scan");
}

export async function resumeScan(): Promise<ScanStatusSnapshot> {
  if (!isTauriRuntime()) return IDLE_SCAN_STATUS;
  return invoke<ScanStatusSnapshot>("resume_scan");
}

export async function cancelScan(): Promise<ScanStatusSnapshot> {
  if (!isTauriRuntime()) return IDLE_SCAN_STATUS;
  return invoke<ScanStatusSnapshot>("cancel_scan");
}

export async function getScanStatus(): Promise<ScanStatusSnapshot> {
  if (!isTauriRuntime()) return IDLE_SCAN_STATUS;
  return invoke<ScanStatusSnapshot>("get_scan_status");
}

export async function subscribeScanEvents(handlers: {
  onProgress: (snap: ScanStatusSnapshot) => void;
  onLog: (entry: ScanLogEntry) => void;
  onFinished: (snap: ScanStatusSnapshot) => void;
}): Promise<() => void> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  const unlisteners: UnlistenFn[] = await Promise.all([
    listen<ScanStatusSnapshot>("scan:progress", (e) => handlers.onProgress(e.payload)),
    listen<ScanLogEntry>("scan:log", (e) => handlers.onLog(e.payload)),
    listen<ScanStatusSnapshot>("scan:finished", (e) => handlers.onFinished(e.payload)),
  ]);
  return () => {
    for (const unlisten of unlisteners) {
      unlisten();
    }
  };
}

export async function listPhotos(params: {
  query?: string;
  filter?: string;
  sort?: string;
  rootId?: number;
  folderId?: number;
  camera?: string;
  lens?: string;
  editingSoftware?: string;
  hdrStatus?: string;
  metadataStatus?: string;
  dateFrom?: number;
  dateTo?: number;
  limit?: number;
  offset?: number;
  cursor?: string | null;
  includeCounts?: boolean;
} = {}): Promise<PhotoPageResponse> {
  if (!isTauriRuntime()) {
    return {
      items: [],
      total: 0,
      hasMore: false,
      nextCursor: null,
      counts: EMPTY_FILTER_COUNTS,
    };
  }
  return invoke<PhotoPageResponse>("list_photos", {
    query: params.query ?? null,
    filter: params.filter ?? null,
    sort: params.sort ?? null,
    rootId: params.rootId ?? null,
    folderId: params.folderId ?? null,
    camera: params.camera ?? null,
    lens: params.lens ?? null,
    editingSoftware: params.editingSoftware ?? null,
    hdrStatus: params.hdrStatus ?? null,
    metadataStatus: params.metadataStatus ?? null,
    dateFrom: params.dateFrom ?? null,
    dateTo: params.dateTo ?? null,
    limit: params.limit ?? 60,
    offset: params.offset ?? 0,
    cursor: params.cursor ?? null,
    includeCounts: params.includeCounts ?? null,
  });
}

export const EMPTY_TIMELINE_OVERVIEW: TimelineOverviewResponse = {
  totalPhotos: 0,
  totalBytes: 0,
  undatedCount: 0,
  years: [],
  onThisDay: [],
};

export async function getTimelineBuckets(
  todayMonth?: number,
  todayDay?: number,
): Promise<TimelineOverviewResponse> {
  if (!isTauriRuntime()) {
    return EMPTY_TIMELINE_OVERVIEW;
  }
  return invoke<TimelineOverviewResponse>("get_timeline_buckets", {
    todayMonth: todayMonth ?? null,
    todayDay: todayDay ?? null,
  });
}

export async function listCatalogExportRows(params: {
  scope: "current" | "all" | "favorites" | "duplicates";
  query?: string;
  filter?: string;
  rootId?: number;
  folderId?: number;
  camera?: string;
  lens?: string;
  editingSoftware?: string;
  hdrStatus?: string;
  metadataStatus?: string;
  dateFrom?: number;
  dateTo?: number;
}): Promise<CatalogExportRow[]> {
  if (!isTauriRuntime()) return [];
  return invoke<CatalogExportRow[]>("list_catalog_export_rows", {
    scope: params.scope,
    query: params.query ?? null,
    filter: params.filter ?? null,
    rootId: params.rootId ?? null,
    folderId: params.folderId ?? null,
    camera: params.camera ?? null,
    lens: params.lens ?? null,
    editingSoftware: params.editingSoftware ?? null,
    hdrStatus: params.hdrStatus ?? null,
    metadataStatus: params.metadataStatus ?? null,
    dateFrom: params.dateFrom ?? null,
    dateTo: params.dateTo ?? null,
  });
}

export const EMPTY_DUPLICATE_GROUPS: DuplicateGroupsResponse = {
  groups: [],
  totalGroups: 0,
  totalFiles: 0,
  totalBytes: 0,
  reclaimableBytes: 0,
  hasMore: false,
  rootBreakdown: [],
};

export async function listDuplicateGroups(params: {
  offset?: number;
  limit?: number;
  rootId?: number | null;
  sort?: "reclaimable-desc" | "copies-desc" | "size-desc";
} = {}): Promise<DuplicateGroupsResponse> {
  if (!isTauriRuntime()) {
    return EMPTY_DUPLICATE_GROUPS;
  }
  return invoke<DuplicateGroupsResponse>("list_duplicate_groups", {
    offset: params.offset ?? 0,
    limit: params.limit ?? 20,
    rootId: params.rootId ?? null,
    sort: params.sort ?? null,
  });
}

export const EMPTY_METADATA_INSIGHTS: MetadataInsightsResponse = {
  totalPhotos: 0,
  totalBytes: 0,
  cameras: [],
  lenses: [],
  workflow: {
    originalUnedited: 0,
    editedCount: 0,
    topSoftware: [],
  },
  hdr: {
    nativeHdr: 0,
    hdrCaptureSdr: 0,
    standardOrUnknown: 0,
  },
  health: {
    complete: 0,
    partial: 0,
    failed: 0,
    unsupported: 0,
    notInspected: 0,
  },
  formats: [],
  rootsNeedingDeepScan: [],
};

export async function getMetadataInsights(): Promise<MetadataInsightsResponse> {
  if (!isTauriRuntime()) {
    return EMPTY_METADATA_INSIGHTS;
  }
  return invoke<MetadataInsightsResponse>("get_metadata_insights");
}

export async function toggleFavorite(photoId: number): Promise<boolean> {
  if (!isTauriRuntime()) return false;
  return invoke<boolean>("toggle_favorite", { photoId });
}

export async function bulkSetFavorite(
  photoIds: number[],
  favorite: boolean,
): Promise<number> {
  if (!isTauriRuntime()) return 0;
  return invoke<number>("bulk_set_favorite", { photoIds, favorite });
}

export async function getLibraryFilterCounts(): Promise<LibraryFilterCounts> {
  if (!isTauriRuntime()) {
    return EMPTY_FILTER_COUNTS;
  }
  return invoke<LibraryFilterCounts>("get_library_filter_counts");
}

export async function getFormatBreakdown(): Promise<FormatBreakdownItem[]> {
  if (!isTauriRuntime()) return [];
  return invoke<FormatBreakdownItem[]>("get_format_breakdown");
}

export async function getPhotoMetadata(
  photoId: number,
): Promise<RichPhotoMetadata | null> {
  if (!isTauriRuntime()) return null;
  return invoke<RichPhotoMetadata>("get_photo_metadata", { photoId });
}

export async function reextractPhotoMetadata(
  photoId: number,
): Promise<ReextractMetadataResult | null> {
  if (!isTauriRuntime()) return null;
  return invoke<ReextractMetadataResult>("reextract_photo_metadata", {
    photoId,
  });
}

export async function revealInExplorer(path: string): Promise<void> {
  if (!isTauriRuntime()) {
    throw new Error("Reveal in Explorer is only available inside the Tauri desktop app.");
  }
  return invoke<void>("reveal_in_explorer", { path });
}

export async function moveDuplicateToRecycleBin(
  photoId: number,
  deleteFromDisk = true,
): Promise<RecycleDuplicateResult> {
  if (!isTauriRuntime()) {
    throw new Error(
      "Deleting duplicates is only available inside the Tauri desktop app.",
    );
  }
  return invoke<RecycleDuplicateResult>("move_duplicate_to_recycle_bin", {
    photoId,
    deleteFromDisk,
  });
}

export async function renamePhoto(
  photoId: number,
  newFileName: string,
): Promise<RenamePhotoResult> {
  if (!isTauriRuntime()) {
    throw new Error("Renaming photos is only available inside the Tauri desktop app.");
  }
  return invoke<RenamePhotoResult>("rename_photo", { photoId, newFileName });
}

export async function copyPhotosToFolder(
  photoIds: number[],
  destDir: string,
): Promise<BulkFileOpResult> {
  if (!isTauriRuntime()) {
    throw new Error("Copying photos is only available inside the Tauri desktop app.");
  }
  return invoke<BulkFileOpResult>("copy_photos_to_folder", {
    photoIds,
    destDir,
  });
}

export async function movePhotosToFolder(
  photoIds: number[],
  destDir: string,
): Promise<BulkFileOpResult> {
  if (!isTauriRuntime()) {
    throw new Error("Moving photos is only available inside the Tauri desktop app.");
  }
  return invoke<BulkFileOpResult>("move_photos_to_folder", {
    photoIds,
    destDir,
  });
}

export async function recyclePhotos(
  photoIds: number[],
  deleteFromDisk = true,
): Promise<BulkRecycleResult> {
  if (!isTauriRuntime()) {
    throw new Error(
      "Deleting photos is only available inside the Tauri desktop app.",
    );
  }
  return invoke<BulkRecycleResult>("recycle_photos", {
    photoIds,
    deleteFromDisk,
  });
}

export async function deleteAllMatchingPhotos(params: {
  query?: string;
  filter?: string;
  rootId?: number;
  folderId?: number;
  camera?: string;
  lens?: string;
  editingSoftware?: string;
  hdrStatus?: string;
  metadataStatus?: string;
  dateFrom?: number;
  dateTo?: number;
  deleteFromDisk: boolean;
}): Promise<BulkRecycleResult> {
  if (!isTauriRuntime()) {
    throw new Error(
      "Deleting photos is only available inside the Tauri desktop app.",
    );
  }
  return invoke<BulkRecycleResult>("delete_all_matching_photos", {
    query: params.query ?? null,
    filter: params.filter ?? null,
    rootId: params.rootId ?? null,
    folderId: params.folderId ?? null,
    camera: params.camera ?? null,
    lens: params.lens ?? null,
    editingSoftware: params.editingSoftware ?? null,
    hdrStatus: params.hdrStatus ?? null,
    metadataStatus: params.metadataStatus ?? null,
    dateFrom: params.dateFrom ?? null,
    dateTo: params.dateTo ?? null,
    deleteFromDisk: params.deleteFromDisk,
  });
}

export async function importDroppedPaths(
  paths: string[],
): Promise<DropImportResult> {
  if (!isTauriRuntime()) {
    return {
      addedRoots: [],
      alreadyMonitoredRoots: [],
      indexedPhotos: 0,
      unsupportedCount: 0,
      firstPhotoId: null,
      firstRootId: null,
      warnings: [],
    };
  }
  return invoke<DropImportResult>("import_dropped_paths", { paths });
}

export async function subscribeDragDrop(handlers: {
  onEnter: (paths: string[]) => void;
  onOver?: () => void;
  onLeave: () => void;
  onDrop: (paths: string[]) => void;
}): Promise<() => void> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  const unlisten = await getCurrentWebview().onDragDropEvent((event) => {
    const payload = event.payload;
    if (payload.type === "enter") {
      handlers.onEnter(payload.paths);
    } else if (payload.type === "over") {
      handlers.onOver?.();
    } else if (payload.type === "leave") {
      handlers.onLeave();
    } else if (payload.type === "drop") {
      handlers.onDrop(payload.paths);
    }
  });
  return unlisten;
}
