import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { TimelinePage } from "../pages/TimelinePage";
import * as tauriApi from "../api/tauri";

vi.mock("../api/tauri", async () => {
  const actual = await vi.importActual<typeof import("../api/tauri")>("../api/tauri");
  return {
    ...actual,
    getTimelineBuckets: vi.fn(),
    listPhotos: vi.fn(),
  };
});

const getTimelineBucketsMock = vi.mocked(tauriApi.getTimelineBuckets);
const listPhotosMock = vi.mocked(tauriApi.listPhotos);

describe("TimelinePage", () => {
  beforeEach(() => {
    getTimelineBucketsMock.mockReset();
    listPhotosMock.mockReset();

    getTimelineBucketsMock.mockResolvedValue({
      totalPhotos: 45,
      totalBytes: 220_000_000,
      undatedCount: 0,
      years: [
        {
          year: 2026,
          count: 30,
          totalBytes: 150_000_000,
          coverPhotoId: 10,
          startTs: 1767225600,
          endTs: 1775001600,
          months: [
            {
              year: 2026,
              month: 3,
              count: 20,
              totalBytes: 100_000_000,
              coverPhotoId: 10,
              startTs: 1772323200,
              endTs: 1775001600,
            },
            {
              year: 2026,
              month: 1,
              count: 10,
              totalBytes: 50_000_000,
              coverPhotoId: 11,
              startTs: 1767225600,
              endTs: 1769904000,
            },
          ],
        },
        {
          year: 2025,
          count: 15,
          totalBytes: 70_000_000,
          coverPhotoId: 2,
          startTs: 1748736000,
          endTs: 1751328000,
          months: [
            {
              year: 2025,
              month: 6,
              count: 15,
              totalBytes: 70_000_000,
              coverPhotoId: 2,
              startTs: 1748736000,
              endTs: 1751328000,
            },
          ],
        },
      ],
      onThisDay: [],
    });

    listPhotosMock.mockResolvedValue({
      items: [
        {
          id: 10,
          folderId: 1,
          folderPath: "D:\\Photos\\Spring",
          folderName: "Spring",
          path: "D:\\Photos\\Spring\\blossom.jpg",
          fileName: "blossom.jpg",
          extension: "JPG",
          formatGroup: "JPEG",
          sizeBytes: 4_500_000,
          width: 4000,
          height: 3000,
          modifiedAt: 1773100800,
          takenAt: 1773100800,
          camera: "Sony A7 IV",
          lens: null,
          favorite: true,
          duplicate: false,
        },
      ],
      total: 1,
      hasMore: false,
      counts: tauriApi.EMPTY_FILTER_COUNTS,
    });
  });

  it("supports multi-select Year and Month filtering, inline photo opening, and Photo Library deep-linking", async () => {
    const user = userEvent.setup();
    const onOpenMetadataFilter = vi.fn();
    const onOpenPhoto = vi.fn();

    render(
      <TimelinePage
        onOpenMetadataFilter={onOpenMetadataFilter}
        onOpenPhoto={onOpenPhoto}
        onOpenScanPopup={vi.fn()}
        onNavigate={vi.fn()}
      />,
    );

    // Defaults to newest year (2026) and shows its months
    await waitFor(() => {
      expect(screen.getByRole("button", { name: /March/i })).toBeInTheDocument();
    });
    expect(screen.getByRole("button", { name: /January/i })).toBeInTheDocument();

    // Multi-select: add 2025 alongside 2026 -> heading shows both years and June appears in Months
    await user.click(screen.getByRole("button", { name: /2025/i }));
    await waitFor(() => {
      expect(screen.getByRole("heading", { name: "2026, 2025" })).toBeInTheDocument();
    });
    expect(screen.getByRole("button", { name: /June/i })).toBeInTheDocument();

    // Multi-select months: pick March AND June across the two selected years
    await user.click(screen.getByRole("button", { name: /March/i }));
    await user.click(screen.getByRole("button", { name: /June/i }));
    await waitFor(() => {
      expect(
        screen.getByRole("heading", { name: "Mar, Jun · 2026, 2025" }),
      ).toBeInTheDocument();
    });

    // Clicking an inline photo opens it directly
    await waitFor(() => {
      expect(screen.getByText("blossom.jpg")).toBeInTheDocument();
    });
    await user.click(screen.getByRole("button", { name: /blossom\.jpg/i }));
    expect(onOpenPhoto).toHaveBeenCalledWith(10);

    // Deselect June & 2025 so only March 2026 remains, then deep-link to Photo Library
    await user.click(screen.getByRole("button", { name: /June/i }));
    await user.click(screen.getByRole("button", { name: /2025/i }));
    await user.click(
      screen.getByRole("button", { name: /Open in Photo Library/i }),
    );
    expect(onOpenMetadataFilter).toHaveBeenCalledWith({
      dateFrom: 1772323200,
      dateTo: 1775001600,
      label: "Date: March 2026",
    });
  });
});
