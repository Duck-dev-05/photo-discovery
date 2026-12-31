import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { PhotoLibraryPage } from "../pages/PhotoLibraryPage";
import * as tauriApi from "../api/tauri";

vi.mock("../api/tauri", async () => {
  const actual = await vi.importActual<typeof import("../api/tauri")>("../api/tauri");
  return {
    ...actual,
    listPhotos: vi.fn(),
    toggleFavorite: vi.fn(),
    bulkSetFavorite: vi.fn(),
    revealInExplorer: vi.fn(),
    renamePhoto: vi.fn(),
    copyPhotosToFolder: vi.fn(),
    movePhotosToFolder: vi.fn(),
    recyclePhotos: vi.fn(),
    deleteAllMatchingPhotos: vi.fn(),
    pickFolder: vi.fn(),
  };
});

const listPhotosMock = vi.mocked(tauriApi.listPhotos);

describe("PhotoLibraryPage", () => {
  beforeEach(() => {
    listPhotosMock.mockReset();
  });

  it("loads photos and queries backend when selecting the RAW filter", async () => {
    listPhotosMock.mockResolvedValue({
      items: [
        {
          id: 101,
          folderId: 1,
          folderPath: "D:\\Photos\\Trip",
          folderName: "Trip",
          path: "D:\\Photos\\Trip\\IMG_001.CR2",
          fileName: "IMG_001.CR2",
          extension: "CR2",
          formatGroup: "RAW",
          sizeBytes: 24_000_000,
          width: 6000,
          height: 4000,
          modifiedAt: 1700000000,
          takenAt: 1700000000,
          camera: "Canon EOS R5",
          lens: null,
          favorite: false,
          duplicate: false,
        },
      ],
      total: 1,
      hasMore: false,
      counts: {
        all: 5,
        favorites: 1,
        raw: 2,
        jpeg: 3,
        heic: 0,
        png: 0,
        webp: 0,
        other: 0,
        duplicates: 0,
      },
    });

    const user = userEvent.setup();
    render(
      <PhotoLibraryPage
        onOpenScanPopup={vi.fn()}
        onNavigate={vi.fn()}
      />,
    );

    await waitFor(() => {
      expect(screen.getByText("IMG_001.CR2")).toBeInTheDocument();
    });

    const rawFilterBtn = screen.getByRole("tab", { name: /raw/i });
    await user.click(rawFilterBtn);

    await waitFor(() => {
      expect(listPhotosMock).toHaveBeenCalledWith(
        expect.objectContaining({ filter: "RAW", offset: 0 }),
      );
    });
  });

  it("renders an empty state when the library has no photos", async () => {
    listPhotosMock.mockResolvedValue({
      items: [],
      total: 0,
      hasMore: false,
      counts: tauriApi.EMPTY_FILTER_COUNTS,
    });

    render(
      <PhotoLibraryPage
        onOpenScanPopup={vi.fn()}
        onNavigate={vi.fn()}
      />,
    );

    await waitFor(() => {
      expect(screen.getByText(/no photos/i)).toBeInTheDocument();
    });
  });

  it("virtualizes large photo lists to keep mounted DOM cards bounded (PERF-004)", async () => {
    const items = Array.from({ length: 500 }, (_, i) => ({
      id: i + 1,
      folderId: 1,
      folderPath: "D:\\Photos\\Bulk",
      folderName: "Bulk",
      path: `D:\\Photos\\Bulk\\IMG_${i}.JPG`,
      fileName: `IMG_${i}.JPG`,
      extension: "JPG",
      formatGroup: "JPEG",
      sizeBytes: 1_500_000,
      width: 4000,
      height: 3000,
      modifiedAt: 1700000000,
      takenAt: 1700000000,
      camera: "Sony A7",
      lens: null,
      favorite: false,
      duplicate: false,
    }));

    listPhotosMock.mockResolvedValue({
      items,
      total: 500,
      hasMore: false,
      nextCursor: null,
      counts: {
        all: 500,
        favorites: 0,
        raw: 0,
        jpeg: 500,
        heic: 0,
        png: 0,
        webp: 0,
        other: 0,
        duplicates: 0,
      },
    });

    render(
      <PhotoLibraryPage
        onOpenScanPopup={vi.fn()}
        onNavigate={vi.fn()}
      />,
    );

    await waitFor(() => {
      expect(screen.getByText("IMG_0.JPG")).toBeInTheDocument();
    });

    const mountedCards = screen.getAllByRole("article");
    expect(mountedCards.length).toBeGreaterThan(0);
    expect(mountedCards.length).toBeLessThan(100);
  });

  it("groups duplicate photos side-by-side by contentHash in the Duplicates filter", async () => {
    listPhotosMock.mockResolvedValue({
      items: [
        {
          id: 1,
          folderId: 1,
          folderPath: "E:\\8-3\\8-3-2018",
          folderName: "8-3-2018",
          path: "E:\\8-3\\8-3-2018\\Anh4.jpg",
          fileName: "Anh4.jpg",
          extension: "JPG",
          formatGroup: "JPEG",
          sizeBytes: 457_062,
          width: 1200,
          height: 900,
          modifiedAt: 1700000000,
          takenAt: 1700000000,
          camera: null,
          lens: null,
          favorite: false,
          duplicate: true,
          contentHash: "hash_alpha",
        },
        {
          id: 2,
          folderId: 1,
          folderPath: "E:\\8-3\\8-3-2018",
          folderName: "8-3-2018",
          path: "E:\\8-3\\8-3-2018\\Anh18.jpg",
          fileName: "Anh18.jpg",
          extension: "JPG",
          formatGroup: "JPEG",
          sizeBytes: 457_062,
          width: 1200,
          height: 900,
          modifiedAt: 1700000000,
          takenAt: 1700000000,
          camera: null,
          lens: null,
          favorite: false,
          duplicate: true,
          contentHash: "hash_alpha",
        },
        {
          id: 3,
          folderId: 1,
          folderPath: "E:\\8-3\\8-3-2018",
          folderName: "8-3-2018",
          path: "E:\\8-3\\8-3-2018\\Anh3.jpg",
          fileName: "Anh3.jpg",
          extension: "JPG",
          formatGroup: "JPEG",
          sizeBytes: 429_609,
          width: 1200,
          height: 900,
          modifiedAt: 1700000000,
          takenAt: 1700000000,
          camera: null,
          lens: null,
          favorite: false,
          duplicate: true,
          contentHash: "hash_beta",
        },
      ],
      total: 3,
      hasMore: false,
      counts: {
        all: 10,
        favorites: 0,
        raw: 0,
        jpeg: 10,
        heic: 0,
        png: 0,
        webp: 0,
        other: 0,
        duplicates: 3,
      },
    });

    const user = userEvent.setup();
    render(
      <PhotoLibraryPage
        onOpenScanPopup={vi.fn()}
        onNavigate={vi.fn()}
      />,
    );

    const dupTab = await screen.findByRole("tab", { name: /duplicates/i });
    await user.click(dupTab);

    await waitFor(() => {
      expect(screen.getByText(/Duplicate Group 1/i)).toBeInTheDocument();
      expect(screen.getByText(/Duplicate Group 2/i)).toBeInTheDocument();
    });
    expect(screen.getByText("Anh4.jpg")).toBeInTheDocument();
    expect(screen.getByText("Anh18.jpg")).toBeInTheDocument();
  });

  it("loads subsequent pages via cursor, deduplicates overlapping IDs, and shows end-of-results", async () => {
    const makeItem = (id: number) => ({
      id,
      folderId: 1,
      folderPath: "D:\\Photos\\Set",
      folderName: "Set",
      path: `D:\\Photos\\Set\\P_${id}.jpg`,
      fileName: `P_${id}.jpg`,
      extension: "JPG",
      formatGroup: "JPEG",
      sizeBytes: 100_000,
      width: 800,
      height: 600,
      modifiedAt: 1700000000 - id,
      takenAt: 1700000000 - id,
      camera: null,
      lens: null,
      favorite: false,
      duplicate: false,
    });

    listPhotosMock
      .mockResolvedValueOnce({
        items: [makeItem(1), makeItem(2)],
        total: 3,
        hasMore: true,
        nextCursor: "1699999998:2",
        counts: {
          all: 3,
          favorites: 0,
          raw: 0,
          jpeg: 3,
          heic: 0,
          png: 0,
          webp: 0,
          other: 0,
          duplicates: 0,
          duplicateGroups: 0,
        },
      })
      .mockResolvedValueOnce({
        // Deliberately repeat ID 2 to verify deduplication on append
        items: [makeItem(2), makeItem(3)],
        total: 0,
        hasMore: false,
        nextCursor: null,
        counts: tauriApi.EMPTY_FILTER_COUNTS,
      });

    render(
      <PhotoLibraryPage
        onOpenScanPopup={vi.fn()}
        onNavigate={vi.fn()}
      />,
    );

    await waitFor(() => {
      expect(screen.getByText("P_3.jpg")).toBeInTheDocument();
    });

    // Cursor pagination requested page 2 exactly once with the returned cursor
    expect(listPhotosMock).toHaveBeenCalledTimes(2);
    expect(listPhotosMock).toHaveBeenNthCalledWith(
      2,
      expect.objectContaining({ cursor: "1699999998:2", includeCounts: false }),
    );
    // ID 2 was deduplicated so only 3 unique cards exist and end-of-results is shown
    expect(screen.getAllByText("P_2.jpg")).toHaveLength(1);
    expect(screen.getByText(/All 3 photos loaded/i)).toBeInTheDocument();
  });

  it("ignores stale page responses when filter changes rapidly", async () => {
    let resolveSlowAll!: (value: import("../types").PhotoPageResponse) => void;
    const slowAllPromise = new Promise<import("../types").PhotoPageResponse>((resolve) => {
      resolveSlowAll = resolve;
    });

    listPhotosMock
      .mockReturnValueOnce(slowAllPromise)
      .mockResolvedValueOnce({
        items: [
          {
            id: 99,
            folderId: 1,
            folderPath: "D:\\RAW",
            folderName: "RAW",
            path: "D:\\RAW\\fresh.ARW",
            fileName: "fresh.ARW",
            extension: "ARW",
            formatGroup: "RAW",
            sizeBytes: 30_000_000,
            width: 6000,
            height: 4000,
            modifiedAt: 1700000000,
            takenAt: 1700000000,
            camera: "Sony",
            lens: null,
            favorite: false,
            duplicate: false,
          },
        ],
        total: 1,
        hasMore: false,
        nextCursor: null,
        counts: {
          all: 2,
          favorites: 0,
          raw: 1,
          jpeg: 1,
          heic: 0,
          png: 0,
          webp: 0,
          other: 0,
          duplicates: 0,
          duplicateGroups: 0,
        },
      });

    const user = userEvent.setup();
    render(
      <PhotoLibraryPage
        onOpenScanPopup={vi.fn()}
        onNavigate={vi.fn()}
      />,
    );

    // Switch to Favorites tab while initial "all" request is still pending
    const favTab = screen.getByRole("tab", { name: /favorites/i });
    await user.click(favTab);

    await waitFor(() => {
      expect(screen.getByText("fresh.ARW")).toBeInTheDocument();
    });

    // Now resolve the stale "all" response — it must NOT overwrite fresh.ARW
    resolveSlowAll({
      items: [
        {
          id: 1,
          folderId: 1,
          folderPath: "D:\\Old",
          folderName: "Old",
          path: "D:\\Old\\stale.jpg",
          fileName: "stale.jpg",
          extension: "JPG",
          formatGroup: "JPEG",
          sizeBytes: 1000,
          width: 100,
          height: 100,
          modifiedAt: 1700000000,
          takenAt: 1700000000,
          camera: null,
          lens: null,
          favorite: false,
          duplicate: false,
        },
      ],
      total: 1,
      hasMore: false,
      nextCursor: null,
      counts: tauriApi.EMPTY_FILTER_COUNTS,
    });

    await waitFor(() => {
      expect(screen.getByText("fresh.ARW")).toBeInTheDocument();
    });
    expect(screen.queryByText("stale.jpg")).not.toBeInTheDocument();
  });

  it("supports selection bar CRUD actions (Rename and Delete to Recycle Bin)", async () => {
    listPhotosMock.mockResolvedValue({
      items: [
        {
          id: 501,
          folderId: 1,
          folderPath: "D:\\Photos\\Trip",
          folderName: "Trip",
          path: "D:\\Photos\\Trip\\IMG_501.JPG",
          fileName: "IMG_501.JPG",
          extension: "JPG",
          formatGroup: "JPEG",
          sizeBytes: 2_500_000,
          width: 4000,
          height: 3000,
          modifiedAt: 1700000000,
          takenAt: 1700000000,
          camera: "Sony ILCE-7M3",
          lens: null,
          favorite: false,
          duplicate: false,
        },
      ],
      total: 1,
      hasMore: false,
      counts: {
        all: 1,
        favorites: 0,
        raw: 0,
        jpeg: 1,
        heic: 0,
        png: 0,
        webp: 0,
        other: 0,
        duplicates: 0,
      },
    });
    vi.mocked(tauriApi.renamePhoto).mockResolvedValue({
      id: 501,
      path: "D:\\Photos\\Trip\\Sunset.JPG",
      fileName: "Sunset.JPG",
      extension: "JPG",
      formatGroup: "JPEG",
    });
    vi.mocked(tauriApi.recyclePhotos).mockResolvedValue({
      deletedIds: [501],
      freedBytes: 2_500_000,
      failedCount: 0,
    });
    vi.mocked(tauriApi.deleteAllMatchingPhotos).mockResolvedValue({
      deletedIds: [501],
      freedBytes: 2_500_000,
      failedCount: 0,
    });

    const user = userEvent.setup();
    render(
      <PhotoLibraryPage
        onOpenScanPopup={vi.fn()}
        onNavigate={vi.fn()}
      />,
    );

    const checkbox = await screen.findByRole("checkbox", {
      name: /select IMG_501\.JPG/i,
    });
    await user.click(checkbox);

    // Rename selected photo
    await user.click(screen.getByRole("button", { name: /^rename$/i }));
    const renameDialog = screen.getByRole("dialog");
    const input = within(renameDialog).getByRole("textbox");
    await user.clear(input);
    await user.type(input, "Sunset.JPG");
    await user.click(within(renameDialog).getByRole("button", { name: /save name/i }));

    expect(tauriApi.renamePhoto).toHaveBeenCalledWith(501, "Sunset.JPG");
    await waitFor(() => {
      expect(screen.getByText("Sunset.JPG")).toBeInTheDocument();
    });

    // Delete selected photo (default: App & Disk)
    await user.click(screen.getByRole("button", { name: /^delete$/i }));
    const deleteDialog = screen.getByRole("dialog");
    await user.click(
      within(deleteDialog).getByRole("button", { name: /delete from app & disk/i }),
    );
    expect(tauriApi.recyclePhotos).toHaveBeenCalledWith([501], true);
  });

  it("supports Remove All (app-only) for the current Photo Library view", async () => {
    listPhotosMock.mockResolvedValue({
      items: [
        {
          id: 701,
          folderId: 1,
          folderPath: "D:\\Photos\\Trip",
          folderName: "Trip",
          path: "D:\\Photos\\Trip\\IMG_701.JPG",
          fileName: "IMG_701.JPG",
          extension: "JPG",
          formatGroup: "JPEG",
          sizeBytes: 1_500_000,
          width: 4000,
          height: 3000,
          modifiedAt: 1700000000,
          takenAt: 1700000000,
          camera: null,
          lens: null,
          favorite: false,
          duplicate: false,
        },
      ],
      total: 12,
      hasMore: true,
      counts: {
        all: 12,
        favorites: 0,
        raw: 0,
        jpeg: 12,
        heic: 0,
        png: 0,
        webp: 0,
        other: 0,
        duplicates: 0,
      },
    });
    vi.mocked(tauriApi.deleteAllMatchingPhotos).mockResolvedValue({
      deletedIds: [701],
      freedBytes: 1_500_000,
      failedCount: 0,
    });

    const user = userEvent.setup();
    render(
      <PhotoLibraryPage
        onOpenScanPopup={vi.fn()}
        onNavigate={vi.fn()}
      />,
    );

    await waitFor(() => {
      expect(screen.getByText("IMG_701.JPG")).toBeInTheDocument();
    });

    await user.click(screen.getByRole("button", { name: /^remove all$/i }));
    const dialog = screen.getByRole("dialog");
    await user.click(
      within(dialog).getByRole("button", { name: /remove all 12 images/i }),
    );

    expect(tauriApi.deleteAllMatchingPhotos).toHaveBeenCalledWith(
      expect.objectContaining({
        filter: "all",
        deleteFromDisk: false,
      }),
    );
  });
});
