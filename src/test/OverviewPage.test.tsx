import { describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { OverviewPage, type OverviewPageProps } from "../pages/OverviewPage";

vi.mock("../api/tauri", async () => {
  const actual = await vi.importActual<typeof import("../api/tauri")>("../api/tauri");
  return {
    ...actual,
    listPhotos: vi.fn().mockResolvedValue({
      items: [],
      total: 0,
      hasMore: false,
      counts: {
        all: 250,
        favorites: 14,
        raw: 40,
        jpeg: 180,
        heic: 20,
        png: 5,
        webp: 5,
        other: 0,
        duplicates: 6,
      },
    }),
    listActivityEvents: vi.fn().mockResolvedValue([]),
  };
});

function makeProps(overrides: Partial<OverviewPageProps> = {}): OverviewPageProps {
  return {
    stats: {
      photoCount: 250,
      folderCount: 12,
      totalBytes: 2_500_000_000,
      duplicateCount: 6,
      recoverableBytes: 42_000_000,
      lastScanAt: 1700001000,
    },
    formatBreakdown: [
      { label: "JPEG", count: 180, totalBytes: 1_200_000_000 },
      { label: "RAW", count: 40, totalBytes: 1_100_000_000 },
    ],
    scanRoots: [
      {
        id: 1,
        path: "D:\\Photos",
        label: "Photos",
        rootType: "folder",
        enabled: true,
        available: true,
        addedAt: 1700000000,
        photoCount: 250,
        totalBytes: 2_500_000_000,
        initialScanStatus: "completed",
        lastSyncedAt: 1700001000,
        lastSyncAttemptAt: 1700001000,
        lastSyncError: null,
      },
    ],
    scanStatus: {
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
    },
    isCancelling: false,
    confirmBeforeCancel: false,
    deviceProfile: {
      id: "dev-1",
      displayName: "Workstation PC",
      createdAt: 1700000000,
    },
    osLabel: "Windows 11 · 64-bit",
    rootError: null,
    onDismissError: vi.fn(),
    onAddFolder: vi.fn(),
    onStartScan: vi.fn(),
    onPauseScan: vi.fn(),
    onResumeScan: vi.fn(),
    onCancelScan: vi.fn(),
    onLocateFolder: vi.fn(),
    onRetryScan: vi.fn(),
    onBrowseFolder: vi.fn(),
    onOpenPhoto: vi.fn(),
    onOpenLibraryFilter: vi.fn(),
    onOpenScanPopup: vi.fn(),
    onOpenScanMode: vi.fn(),
    onNavigate: vi.fn(),
    ...overrides,
  };
}

describe("OverviewPage", () => {
  it("renders existing library stats, device profile, and triggers scan", async () => {
    const user = userEvent.setup();
    const onStartScan = vi.fn();
    render(<OverviewPage {...makeProps({ onStartScan })} />);

    await waitFor(() => {
      expect(screen.getByText("250")).toBeInTheDocument();
    });
    expect(screen.getByText("Workstation PC")).toBeInTheDocument();
    expect(screen.getByText(/your photo library at a glance/i)).toBeInTheDocument();

    const scanBtn = screen.getByRole("button", { name: /^scan photos$/i });
    await user.click(scanBtn);
    expect(onStartScan).toHaveBeenCalledTimes(1);
  });

  it("deep-links into Photo Library when clicking Favorites quick collection", async () => {
    const user = userEvent.setup();
    const onOpenLibraryFilter = vi.fn();
    render(<OverviewPage {...makeProps({ onOpenLibraryFilter })} />);

    const favButton = await screen.findByRole("button", { name: /favorites/i });
    await user.click(favButton);
    expect(onOpenLibraryFilter).toHaveBeenCalledWith("favorites");
  });

  it("renders first-time empty library state with folder and drive actions", async () => {
    const user = userEvent.setup();
    const onAddFolder = vi.fn();
    render(
      <OverviewPage
        {...makeProps({
          stats: {
            photoCount: 0,
            folderCount: 0,
            totalBytes: 0,
            duplicateCount: 0,
            recoverableBytes: 0,
            lastScanAt: null,
          },
          formatBreakdown: [],
          scanRoots: [],
          onAddFolder,
        })}
      />,
    );

    expect(screen.getByText(/your photo library is empty/i)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /add folder to scan/i }));
    expect(onAddFolder).toHaveBeenCalledTimes(1);
  });

  it("renders active scan progress with Pause and Cancel controls", async () => {
    const user = userEvent.setup();
    const onPauseScan = vi.fn();
    const onCancelScan = vi.fn();
    render(
      <OverviewPage
        {...makeProps({
          scanStatus: {
            ...makeProps().scanStatus,
            state: "scanning",
            progressPercent: null,
            itemsInspected: 1200,
            photosIndexed: 450,
            foldersVisited: 24,
            elapsedSec: 65,
          },
          onPauseScan,
          onCancelScan,
        })}
      />,
    );

    expect(screen.getByText(/scanning in progress/i)).toBeInTheDocument();
    expect(screen.getByText(/01:05/)).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: /^pause$/i }));
    expect(onPauseScan).toHaveBeenCalledTimes(1);

    await user.click(screen.getByRole("button", { name: /^cancel$/i }));
    expect(onCancelScan).toHaveBeenCalledTimes(1);
  });

  it("renders failed scan state without showing 100% and provides Retry Scan", async () => {
    const user = userEvent.setup();
    const onRetryScan = vi.fn();
    render(
      <OverviewPage
        {...makeProps({
          scanStatus: {
            ...makeProps().scanStatus,
            state: "failed",
            error: "Drive disconnected during scan.",
          },
          onRetryScan,
        })}
      />,
    );

    expect(screen.getByText(/drive disconnected during scan/i)).toBeInTheDocument();
    expect(screen.queryByText("100%")).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: /retry scan/i }));
    expect(onRetryScan).toHaveBeenCalledTimes(1);
  });
});
