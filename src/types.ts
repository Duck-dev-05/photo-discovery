export type NavSection =
  | "overview"
  | "library"
  | "timeline"
  | "duplicates"
  | "insights"
  | "folders"
  | "activity"
  | "settings";

export type ScanSetupMode = "folders" | "drives";

export interface ActiveScanContext {
  scanType: "folder" | "drive";
  locations: string[];
}

export type ThemePreference = "system" | "light" | "dark";

export interface AppPreferences {
  theme: ThemePreference;
  startupSection: NavSection;
  confirmBeforeCancel: boolean;
  showDetailedPaths: boolean;
}

export interface DeviceProfile {
  /** Stable internal local identifier; never exposed as a hardware serial. */
  id: string;
  /** User-editable display name for this computer's local profile. */
  displayName: string;
  /** Unix timestamp (seconds) when this local profile was first created. */
  createdAt: number;
}

export type ScanVisualState =
  | "not-started"
  | "preparing"
  | "scanning"
  | "paused"
  | "completed"
  | "interrupted"
  | "failed";

export interface LibraryStats {
  photoCount: number;
  folderCount: number;
  totalBytes: number;
  duplicateCount: number;
  recoverableBytes: number;
  lastScanAt: number | null;
}

export interface ActivityEvent {
  id: number;
  sessionId: number | null;
  kind: string;
  message: string;
  source: string | null;
  status: string;
  createdAt: number;
}

export interface ScanSessionRecord {
  id: number;
  startedAt: number;
  finishedAt: number | null;
  durationSec: number | null;
  status: "running" | "completed" | "cancelled" | "failed" | string;
  scanMode: ScanMode | string;
  foldersScanned: number;
  photosFound: number;
  filesExamined: number;
  imagesInserted: number;
  imagesUpdated: number;
  imagesMissing: number;
  directoriesSkipped: number;
  errorCount: number;
  error: string | null;
}

export type ScanMode = "initial" | "incremental" | "quick" | "deep";

export type ManualScanMode = "quick" | "deep";

export type ReconciliationState = "pending" | "running" | "completed" | "skipped";

export interface ScanStatusSnapshot {
  state: ScanVisualState;
  scanMode: ScanMode;
  sessionId: number | null;
  progressPercent: number | null;
  phaseIndex: number;
  currentPath: string | null;
  itemsInspected: number;
  photosIndexed: number;
  imagesInserted: number;
  imagesUpdated: number;
  imagesMissing: number;
  unchangedSkipped?: number;
  filesVerified?: number;
  filesRehashed?: number;
  metadataUpdated?: number;
  reconciliationState?: ReconciliationState;
  foldersVisited: number;
  directoriesSkipped: number;
  errorCount: number;
  elapsedSec: number;
  error: string | null;
}

export interface ScanRoot {
  id: number;
  path: string;
  label: string;
  rootType: "folder" | "drive";
  enabled: boolean;
  addedAt: number;
  photoCount: number;
  totalBytes: number;
  available: boolean;
  initialScanStatus: "pending" | "in_progress" | "completed" | "partial" | "failed";
  lastSyncedAt: number | null;
  lastSyncAttemptAt: number | null;
  lastSyncError: string | null;
}

export interface LocalDrive {
  letter: string;
  path: string;
  label: string;
  available: boolean;
}

export interface FolderEntry {
  id: number;
  rootId: number;
  parentId: number | null;
  path: string;
  name: string;
  photoCount: number;
  hasChildren: boolean;
}

export interface AppError {
  code: string;
  message: string;
}

export interface PhotoItem {
  id: number;
  folderId: number;
  folderPath: string;
  folderName: string;
  path: string;
  fileName: string;
  extension: string;
  formatGroup: string;
  sizeBytes: number;
  width: number | null;
  height: number | null;
  modifiedAt: number | null;
  takenAt: number | null;
  camera: string | null;
  lens: string | null;
  editingSoftware?: string | null;
  metadataStatus?: string;
  favorite: boolean;
  duplicate: boolean;
  contentHash?: string | null;
}

export type ExtractionStatus =
  | "complete"
  | "partial"
  | "unsupported"
  | "failed"
  | "not_inspected";

export interface AlternateValue {
  source: string;
  fieldName?: string;
  value: string;
}

export interface FieldProvenance {
  field: string;
  selectedValue: string;
  rawValue: string;
  rawFieldName?: string;
  source: string;
  state: string;
  resolutionReason: string;
  alternates?: AlternateValue[];
}

export interface CaptureDeviceInfo {
  rawMake?: string;
  rawModel?: string;
  normalizedManufacturer?: string;
  normalizedModel?: string;
  displayName?: string;
  bodySerial?: string;
  ownerName?: string;
  source?: string;
}

export interface LensInfo {
  make?: string;
  model?: string;
  serial?: string;
  source?: string;
}

export interface SoftwareEntry {
  raw: string;
  normalized: string;
  version?: string;
  source: string;
}

export interface CameraSettings {
  exposureTime?: string;
  fNumber?: string;
  iso?: number;
  focalLength?: string;
  focalLength35mm?: string;
  exposureProgram?: string;
  exposureMode?: string;
  exposureBias?: string;
  meteringMode?: string;
  flash?: string;
  whiteBalance?: string;
  sceneCaptureType?: string;
  digitalZoomRatio?: string;
}

export interface CaptureTimeInfo {
  dateTimeOriginal?: string;
  dateTimeDigitized?: string;
  dateTime?: string;
  offsetTimeOriginal?: string;
  subSecTimeOriginal?: string;
  xmpCreateDate?: string;
  xmpModifyDate?: string;
}

export interface GpsInfo {
  latitude: number;
  longitude: number;
  altitudeMeters?: number;
  dateStamp?: string;
  processingMethod?: string;
}

export interface TechnicalInfo {
  orientation?: number;
  colorSpace?: string;
  iccProfile?: string;
  bitsPerSample?: string;
  compression?: string;
  xResolution?: string;
  yResolution?: string;
}

export interface IptcInfo {
  title?: string;
  headline?: string;
  caption?: string;
  keywords?: string[];
  creator?: string;
  copyright?: string;
  credit?: string;
  source?: string;
  dateCreated?: string;
  city?: string;
  state?: string;
  country?: string;
  instructions?: string;
  jobId?: string;
}

export interface XmpInfo {
  creatorTool?: string;
  title?: string;
  description?: string;
  creator?: string;
  rights?: string;
  rating?: number;
  label?: string;
  subjects?: string[];
  hierarchicalSubjects?: string[];
  processVersion?: string;
  cameraProfile?: string;
  hasDevelopSettings?: boolean;
  hasCrop?: boolean;
  exposureAdjustment?: string;
  whiteBalanceMode?: string;
}

export interface RawContainerInfo {
  format: string;
  containerExifFound: boolean;
  embeddedPreviewInspected: boolean;
  embeddedPreviewCamera?: string;
}

export interface MakerNotesInfo {
  present: boolean;
  vendor?: string;
  byteLength: number;
}

export type HdrStatus = "hdr" | "hdr_capture_sdr_output" | "unknown";

export interface HdrEvidence {
  source: string;
  indicator: string;
  kind: string;
  rawValue?: string;
}

export interface UltraHdrDetails {
  baseWidth: number;
  baseHeight: number;
  gainmapWidth: number;
  gainmapHeight: number;
  maxContentBoost: number;
  minContentBoost: number;
  maxBoostStops: number;
  hdrCapacityMin: number;
  hdrCapacityMax: number;
  peakLuminanceNits: number;
  gamma: number;
  useBaseColorGamut: boolean;
}

export interface HdrInfo {
  status: HdrStatus;
  isHdr: boolean;
  hdrCaptureMode: boolean;
  hdrOutputEncoding: boolean;
  hasGainMap: boolean;
  verifiedByLibultrahdr?: boolean;
  transferFunction?: string;
  gainMapFormat?: string;
  ultrahdr?: UltraHdrDetails;
  evidence?: HdrEvidence[];
}

export interface RichPhotoMetadata {
  extractionStatus: ExtractionStatus;
  sources?: string[];
  captureDevice?: CaptureDeviceInfo;
  lensInfo?: LensInfo;
  editingSoftware?: SoftwareEntry[];
  hdr?: HdrInfo;
  cameraSettings?: CameraSettings;
  captureTime?: CaptureTimeInfo;
  gps?: GpsInfo;
  technical?: TechnicalInfo;
  iptc?: IptcInfo;
  xmp?: XmpInfo;
  rawInfo?: RawContainerInfo;
  makerNotes?: MakerNotesInfo;
  pngText?: Record<string, string>;
  provenance?: FieldProvenance[];
  warnings?: string[];
}

export interface LibraryFilterCounts {
  all: number;
  favorites: number;
  raw: number;
  jpeg: number;
  heic: number;
  png: number;
  webp: number;
  other: number;
  duplicates: number;
  duplicateGroups?: number;
}

export interface PhotoPageResponse {
  items: PhotoItem[];
  total: number;
  totalGroups?: number | null;
  hasMore: boolean;
  nextCursor?: string | null;
  counts: LibraryFilterCounts;
}

export interface FormatBreakdownItem {
  label: string;
  count: number;
  totalBytes: number;
}

export interface LibraryMetadataFilter {
  rootId?: number;
  folderId?: number;
  camera?: string;
  lens?: string;
  editingSoftware?: string;
  hdrStatus?: HdrStatus;
  metadataStatus?: ExtractionStatus;
  dateFrom?: number;
  dateTo?: number;
  label: string;
}

export interface ReextractMetadataResult {
  metadata: RichPhotoMetadata;
  width: number | null;
  height: number | null;
  camera: string | null;
  lens: string | null;
  takenAt: number | null;
  editingSoftware: string | null;
  metadataStatus: string;
}

export interface DuplicateGroupItem extends PhotoItem {
  rootId: number;
  rootLabel: string;
  rootPath: string;
}

export interface DuplicateGroup {
  contentHash: string;
  copyCount: number;
  fileSizeBytes: number;
  totalBytes: number;
  reclaimableBytes: number;
  items: DuplicateGroupItem[];
}

export interface DuplicateRootBreakdown {
  rootId: number;
  rootLabel: string;
  rootPath: string;
  copyCount: number;
  groupCount: number;
  totalBytes: number;
  reclaimableBytes: number;
}

export interface DuplicateGroupsResponse {
  groups: DuplicateGroup[];
  totalGroups: number;
  totalFiles: number;
  totalBytes: number;
  reclaimableBytes: number;
  hasMore: boolean;
  rootBreakdown: DuplicateRootBreakdown[];
}

export interface RecycleDuplicateResult {
  deletedPhotoId: number;
  remainingInGroup: number;
  freedBytes: number;
}

export interface RenamePhotoResult {
  id: number;
  path: string;
  fileName: string;
  extension: string;
  formatGroup: string;
}

export interface BulkFileOpResult {
  succeeded: number;
  skipped: number;
  destDir: string;
  movedIds: number[];
  errors: string[];
}

export interface BulkRecycleResult {
  deletedIds: number[];
  freedBytes: number;
  failedCount: number;
}

export interface TimelineMonthBucket {
  year: number;
  month: number;
  count: number;
  totalBytes: number;
  coverPhotoId: number | null;
  startTs: number;
  endTs: number;
}

export interface TimelineYearBucket {
  year: number;
  count: number;
  totalBytes: number;
  coverPhotoId: number | null;
  startTs: number;
  endTs: number;
  months: TimelineMonthBucket[];
}

export interface TimelineOverviewResponse {
  totalPhotos: number;
  totalBytes: number;
  undatedCount: number;
  years: TimelineYearBucket[];
  onThisDay: PhotoItem[];
}

export interface CatalogExportRow {
  id: number;
  fileName: string;
  path: string;
  folderName: string;
  extension: string;
  sizeBytes: number;
  width: number | null;
  height: number | null;
  takenAt: number | null;
  modifiedAt: number | null;
  camera: string | null;
  lens: string | null;
  editingSoftware: string | null;
  metadataStatus: string;
  favorite: boolean;
  contentHash: string | null;
}

export interface InsightBucket {
  label: string;
  count: number;
  totalBytes: number;
}

export interface MetadataHealthSummary {
  complete: number;
  partial: number;
  failed: number;
  unsupported: number;
  notInspected: number;
}

export interface HdrBreakdown {
  nativeHdr: number;
  hdrCaptureSdr: number;
  standardOrUnknown: number;
}

export interface EditingWorkflowSummary {
  originalUnedited: number;
  editedCount: number;
  topSoftware: InsightBucket[];
}

export interface MetadataInsightsResponse {
  totalPhotos: number;
  totalBytes: number;
  cameras: InsightBucket[];
  lenses: InsightBucket[];
  workflow: EditingWorkflowSummary;
  hdr: HdrBreakdown;
  health: MetadataHealthSummary;
  formats: FormatBreakdownItem[];
  rootsNeedingDeepScan: number[];
}

export interface ScanLogEntry {
  id: string;
  severity: "warning" | "error" | "info";
  title: string;
  path?: string;
  detail: string;
}

export interface DropImportResult {
  addedRoots: ScanRoot[];
  alreadyMonitoredRoots: number[];
  indexedPhotos: number;
  unsupportedCount: number;
  firstPhotoId: number | null;
  firstRootId: number | null;
  warnings: string[];
}
