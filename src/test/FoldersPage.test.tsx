import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { FoldersPage } from "../pages/FoldersPage";
import * as tauriApi from "../api/tauri";
import type { ScanRoot } from "../types";

vi.mock("../api/tauri", async () => {
  const actual =
    await vi.importActual<typeof import("../api/tauri")>("../api/tauri");
  return {
    ...actual,
    listPhotos: vi.fn(),
    listFolders: vi.fn(),
  };
});

const listPhotosMock = vi.mocked(tauriApi.listPhotos);

const rootItem: ScanRoot = {
  id: 12,
  path: "D:\\Photos\\Trips",
  label: "Trips",
  rootType: "folder",
  enabled: true,
  addedAt: 1700000000,
  photoCount: 15,
  totalBytes: 48_000_000,
  available: true,
  initialScanStatus: "completed",
  lastSyncedAt: 1700000100,
  lastSyncAttemptAt: 1700000100,
  lastSyncError: null,
};

describe("FoldersPage", () => {
  beforeEach(() => {
    listPhotosMock.mockReset();
    listPhotosMock.mockResolvedValue({
      items: [
        {
          id: 901,
          folderId: 3,
          folderPath: "D:\\Photos\\Trips",
          folderName: "Trips",
          path: "D:\\Photos\\Trips\\beach.jpg",
          fileName: "beach.jpg",
          extension: "JPG",
          formatGroup: "JPEG",
          sizeBytes: 2_000_000,
          width: 4000,
          height: 3000,
          modifiedAt: 1700000000,
          takenAt: 1700000000,
          camera: "Nikon Z6",
          lens: null,
          favorite: false,
          duplicate: false,
        },
      ],
      total: 1,
      hasMore: false,
      counts: tauriApi.EMPTY_FILTER_COUNTS,
    });
  });

  it("supports per-root Quick/Deep Scan and deep-linking into Photo Library", async () => {
    const user = userEvent.setup();
    const onStartScan = vi.fn();
    const onOpenInLibrary = vi.fn();
    const onOpenPhoto = vi.fn();

    render(
      <FoldersPage
        scanRoots={[rootItem]}
        rootError={null}
        onDismissError={vi.fn()}
        onAddFolder={vi.fn()}
        onToggleRoot={vi.fn()}
        onRemoveRoot={vi.fn()}
        onStartScan={onStartScan}
        onOpenInLibrary={onOpenInLibrary}
        onOpenPhoto={onOpenPhoto}
        onOpenScanPopup={vi.fn()}
        onNavigate={vi.fn()}
      />,
    );

    await waitFor(() => {
      expect(screen.getByText("beach.jpg")).toBeInTheDocument();
    });

    await user.click(screen.getByRole("button", { name: "Quick Scan" }));
    expect(onStartScan).toHaveBeenCalledWith([12], "quick");

    await user.click(screen.getByRole("button", { name: "Deep Scan" }));
    expect(onStartScan).toHaveBeenCalledWith([12], "deep");

    await user.click(
      screen.getByRole("button", { name: /Open in Photo Library/i }),
    );
    expect(onOpenInLibrary).toHaveBeenCalledWith({
      rootId: 12,
      folderId: undefined,
      label: "Location: Trips",
    });
  });
});
