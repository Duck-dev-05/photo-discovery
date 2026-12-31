import { describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { InsightsPage } from "../pages/InsightsPage";

vi.mock("../api/tauri", async () => {
  const actual = await vi.importActual<typeof import("../api/tauri")>("../api/tauri");
  return {
    ...actual,
    getMetadataInsights: vi.fn().mockResolvedValue({
      totalPhotos: 120,
      totalBytes: 1_500_000_000,
      cameras: [
        { label: "Sony ILCE-7M3", count: 80, totalBytes: 1_000_000_000 },
        { label: "Nikon D5000", count: 40, totalBytes: 500_000_000 },
      ],
      lenses: [
        { label: "FE 35mm F1.4 GM", count: 75, totalBytes: 950_000_000 },
      ],
      workflow: {
        originalUnedited: 90,
        editedCount: 30,
        topSoftware: [
          { label: "Adobe Lightroom Classic", count: 30, totalBytes: 300_000_000 },
        ],
      },
      hdr: {
        nativeHdr: 12,
        hdrCaptureSdr: 8,
        standardOrUnknown: 100,
      },
      health: {
        complete: 100,
        partial: 15,
        failed: 2,
        unsupported: 3,
        notInspected: 0,
      },
      formats: [
        { label: "RAW", count: 50, totalBytes: 1_100_000_000 },
        { label: "JPEG", count: 70, totalBytes: 400_000_000 },
      ],
      rootsNeedingDeepScan: [1, 2],
    }),
  };
});

describe("InsightsPage", () => {
  it("renders camera, lens, workflow, HDR, and health breakdowns with click-to-filter actions", async () => {
    const user = userEvent.setup();
    const onOpenMetadataFilter = vi.fn();
    const onOpenLibraryFilter = vi.fn();
    const onStartDeepScan = vi.fn();

    render(
      <InsightsPage
        onOpenMetadataFilter={onOpenMetadataFilter}
        onOpenLibraryFilter={onOpenLibraryFilter}
        onStartDeepScan={onStartDeepScan}
        onOpenScanPopup={vi.fn()}
        onNavigate={vi.fn()}
      />,
    );

    await waitFor(() => {
      expect(screen.getByText("Sony ILCE-7M3")).toBeInTheDocument();
    });

    expect(screen.getByText("FE 35mm F1.4 GM")).toBeInTheDocument();
    expect(screen.getByText("Adobe Lightroom Classic")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: /Sony ILCE-7M3/i }));
    expect(onOpenMetadataFilter).toHaveBeenCalledWith({
      camera: "Sony ILCE-7M3",
      label: "Camera: Sony ILCE-7M3",
    });

    await user.click(screen.getByRole("button", { name: /Native HDR/i }));
    expect(onOpenMetadataFilter).toHaveBeenCalledWith({
      hdrStatus: "hdr",
      label: "Dynamic Range: Native HDR",
    });

    await user.click(screen.getByRole("button", { name: /Deep Scan Incomplete/i }));
    expect(onStartDeepScan).toHaveBeenCalledWith([1, 2]);
  });
});
