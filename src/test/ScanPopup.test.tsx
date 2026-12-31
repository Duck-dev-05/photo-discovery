import { describe, expect, it, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import {
  ScanPopup,
  formatElapsedTime,
  inferScanContext,
  resolveScanProgressPercent,
  type ScanPopupProps,
} from "../components/ScanPopup";
import type { ScanRoot, ScanStatusSnapshot } from "../types";

const IDLE_STATUS: ScanStatusSnapshot = {
  state: "not-started",
  scanMode: "incremental",
  sessionId: null,
  progressPercent: 0,
  phaseIndex: -1,
  currentPath: null,
  itemsInspected: 0,
  photosIndexed: 0,
  imagesInserted: 0,
  imagesUpdated: 0,
  imagesMissing: 0,
  foldersVisited: 0,
  directoriesSkipped: 0,
  errorCount: 0,
  elapsedSec: 0,
  error: null,
};

const SAMPLE_ROOT: ScanRoot = {
  id: 1,
  path: "D:\\Photos\\Vacation",
  label: "Vacation",
  rootType: "folder",
  enabled: true,
  available: true,
  addedAt: 1700000000,
  photoCount: 120,
  totalBytes: 512_000_000,
  initialScanStatus: "completed",
  lastSyncedAt: 1700001000,
  lastSyncAttemptAt: 1700001000,
  lastSyncError: null,
};

function makeProps(overrides: Partial<ScanPopupProps> = {}): ScanPopupProps {
  return {
    open: true,
    onClose: vi.fn(),
    scanRoots: [SAMPLE_ROOT],
    localDrives: [
      {
        letter: "D:",
        path: "D:\\",
        label: "Data (D:)",
        available: true,
      },
    ],
    scanStatus: IDLE_STATUS,
    scanLogs: [],
    activeScanContext: null,
    setupMode: "folders",
    onChangeSetupMode: vi.fn(),
    isStartingScan: false,
    isCancelling: false,
    rootError: null,
    onDismissError: vi.fn(),
    onAddFolder: vi.fn(),
    onToggleRoot: vi.fn(),
    onRemoveRoot: vi.fn(),
    onStartScan: vi.fn(),
    onScanDrives: vi.fn(),
    onRefreshDrives: vi.fn(),
    onPauseScan: vi.fn(),
    onResumeScan: vi.fn(),
    onCancelScan: vi.fn(),
    showDetailedPaths: true,
    confirmBeforeCancel: false,
    onNavigate: vi.fn(),
    ...overrides,
  };
}

describe("ScanPopup helpers", () => {
  it("formats elapsed seconds into MM:SS and H:MM:SS", () => {
    expect(formatElapsedTime(0)).toBe("00:00");
    expect(formatElapsedTime(65)).toBe("01:05");
    expect(formatElapsedTime(3661)).toBe("1:01:01");
  });

  it("resolves scan progress percent for active, indeterminate, and completed states", () => {
    expect(resolveScanProgressPercent({ ...IDLE_STATUS, state: "completed" })).toBe(100);
    expect(
      resolveScanProgressPercent({
        ...IDLE_STATUS,
        state: "scanning",
        progressPercent: null,
      }),
    ).toBeNull();
    expect(
      resolveScanProgressPercent({
        ...IDLE_STATUS,
        state: "scanning",
        progressPercent: 42.6,
      }),
    ).toBe(43);
    expect(resolveScanProgressPercent(IDLE_STATUS)).toBe(0);
  });

  it("infers folder vs drive scan context from roots", () => {
    const folderCtx = inferScanContext(null, [SAMPLE_ROOT]);
    expect(folderCtx.scanType).toBe("folder");
    expect(folderCtx.locations).toEqual(["Vacation"]);

    const driveCtx = inferScanContext(null, [
      { ...SAMPLE_ROOT, path: "D:\\", label: "D:\\" },
    ]);
    expect(driveCtx.scanType).toBe("drive");
  });
});

describe("ScanPopup component", () => {
  it("starts a folder scan when selecting a folder and clicking Start Folder Scan", async () => {
    const user = userEvent.setup();
    const onStartScan = vi.fn();
    render(<ScanPopup {...makeProps({ onStartScan })} />);

    const checkbox = screen.getByRole("checkbox", { name: /vacation/i });
    if (!(checkbox as HTMLInputElement).checked) {
      await user.click(checkbox);
    }

    const startBtn = screen.getByRole("button", { name: /start folder scan/i });
    await user.click(startBtn);
    expect(onStartScan).toHaveBeenCalledTimes(1);
  });

  it("exposes Pause and Stop controls during an active scan", async () => {
    const user = userEvent.setup();
    const onPauseScan = vi.fn();
    const onCancelScan = vi.fn();
    render(
      <ScanPopup
        {...makeProps({
          scanStatus: {
            ...IDLE_STATUS,
            state: "scanning",
            photosIndexed: 45,
            foldersVisited: 8,
            currentPath: "D:\\Photos\\Vacation\\IMG_001.JPG",
          },
          onPauseScan,
          onCancelScan,
        })}
      />,
    );

    await user.click(screen.getByRole("button", { name: /pause/i }));
    expect(onPauseScan).toHaveBeenCalledTimes(1);

    await user.click(screen.getByRole("button", { name: /cancel scan|stop scan/i }));
    expect(onCancelScan).toHaveBeenCalledTimes(1);
  });

  it("exposes Resume button when scan is paused", async () => {
    const user = userEvent.setup();
    const onResumeScan = vi.fn();
    render(
      <ScanPopup
        {...makeProps({
          scanStatus: {
            ...IDLE_STATUS,
            state: "paused",
            photosIndexed: 12,
          },
          onResumeScan,
        })}
      />,
    );

    await user.click(screen.getByRole("button", { name: /resume/i }));
    expect(onResumeScan).toHaveBeenCalledTimes(1);
  });

  it("auto-expands and displays both warnings and errors when scan completes with issues", () => {
    render(
      <ScanPopup
        {...makeProps({
          scanStatus: {
            ...IDLE_STATUS,
            state: "completed",
            photosIndexed: 25,
            directoriesSkipped: 1,
            errorCount: 2,
          },
          scanLogs: [
            {
              id: "warn-1",
              severity: "warning",
              title: "Skipped inaccessible folder",
              path: "D:\\Photos\\Locked",
              detail: "Access is denied.",
            },
            {
              id: "err-1",
              severity: "error",
              title: "Unavailable location: USB Drive",
              path: "E:\\",
              detail: "Drive disconnected.",
            },
          ],
        })}
      />,
    );

    expect(screen.getByText("Skipped inaccessible folder")).toBeInTheDocument();
    expect(screen.getByText("Unavailable location: USB Drive")).toBeInTheDocument();
    expect(screen.getByText(/1 warning/i)).toBeInTheDocument();
    expect(screen.getByText(/1 error/i)).toBeInTheDocument();
  });

  it("allows selecting Deep Scan and passes scanMode to onStartScan", async () => {
    const user = userEvent.setup();
    const onStartScan = vi.fn();
    render(<ScanPopup {...makeProps({ onStartScan })} />);

    await user.click(screen.getByRole("radio", { name: /deep scan/i }));
    await user.click(screen.getByRole("button", { name: /start folder scan/i }));

    expect(onStartScan).toHaveBeenCalledWith([1], "deep");
  });

  it("renders Deep Scan verification metrics and reconciliation state", async () => {
    const user = userEvent.setup();
    render(
      <ScanPopup
        {...makeProps({
          scanStatus: {
            ...IDLE_STATUS,
            state: "completed",
            scanMode: "deep",
            photosIndexed: 120,
            filesVerified: 120,
            filesRehashed: 120,
            metadataUpdated: 4,
            reconciliationState: "completed",
          },
        })}
      />,
    );

    await user.click(screen.getByRole("tab", { name: /last scan/i }));
    expect(screen.getByText("Files Verified")).toBeInTheDocument();
    expect(screen.getByText(/120 rehashed · 4 metadata/i)).toBeInTheDocument();
    expect(screen.getByText("Reconciliation")).toBeInTheDocument();
    expect(screen.getByText("Deep scan")).toBeInTheDocument();
  });
});
