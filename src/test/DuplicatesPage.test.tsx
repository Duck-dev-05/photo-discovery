import { describe, expect, it, vi } from "vitest";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { DuplicatesPage } from "../pages/DuplicatesPage";
import { buildDuplicatesPdfBytes } from "../utils/pdfReport";
import { buildDuplicatesXlsxBytes } from "../utils/duplicateExports";
import * as tauriApi from "../api/tauri";

vi.mock("../api/tauri", async () => {
  const actual = await vi.importActual<typeof import("../api/tauri")>("../api/tauri");
  return {
    ...actual,
    listDuplicateGroups: vi.fn().mockResolvedValue({
      totalGroups: 1,
      totalFiles: 2,
      totalBytes: 24_000_000,
      reclaimableBytes: 12_000_000,
      hasMore: false,
      rootBreakdown: [
        {
          rootId: 1,
          rootLabel: "Photos Drive",
          rootPath: "D:\\Photos",
          copyCount: 2,
          groupCount: 1,
          totalBytes: 24_000_000,
          reclaimableBytes: 12_000_000,
        },
      ],
      groups: [
        {
          contentHash: "blake3-abc123",
          copyCount: 2,
          fileSizeBytes: 12_000_000,
          totalBytes: 24_000_000,
          reclaimableBytes: 12_000_000,
          items: [
            {
              id: 101,
              folderId: 10,
              folderPath: "D:\\Photos\\2026",
              folderName: "2026",
              path: "D:\\Photos\\2026\\IMG_0001.JPG",
              fileName: "IMG_0001.JPG",
              extension: "JPG",
              formatGroup: "JPEG",
              sizeBytes: 12_000_000,
              width: 6000,
              height: 4000,
              modifiedAt: 1700001000,
              takenAt: 1700000500,
              camera: "Sony ILCE-7M3",
              lens: "FE 35mm F1.4 GM",
              editingSoftware: null,
              metadataStatus: "complete",
              favorite: false,
              duplicate: true,
              contentHash: "blake3-abc123",
              rootId: 1,
              rootLabel: "Photos Drive",
              rootPath: "D:\\Photos",
            },
            {
              id: 102,
              folderId: 11,
              folderPath: "D:\\Photos\\Backup",
              folderName: "Backup",
              path: "D:\\Photos\\Backup\\IMG_0001_copy.JPG",
              fileName: "IMG_0001_copy.JPG",
              extension: "JPG",
              formatGroup: "JPEG",
              sizeBytes: 12_000_000,
              width: 6000,
              height: 4000,
              modifiedAt: 1700002000,
              takenAt: 1700000500,
              camera: "Sony ILCE-7M3",
              lens: "FE 35mm F1.4 GM",
              editingSoftware: "Adobe Lightroom Classic",
              metadataStatus: "complete",
              favorite: false,
              duplicate: true,
              contentHash: "blake3-abc123",
              rootId: 1,
              rootLabel: "Photos Drive",
              rootPath: "D:\\Photos",
            },
          ],
        },
      ],
    }),
    toggleFavorite: vi.fn().mockResolvedValue(true),
    revealInExplorer: vi.fn().mockResolvedValue(undefined),
    saveExportFile: vi.fn().mockResolvedValue("C:\\Exports\\report.pdf"),
    moveDuplicateToRecycleBin: vi.fn().mockResolvedValue({
      deletedPhotoId: 102,
      remainingInGroup: 1,
      freedBytes: 12_000_000,
    }),
  };
});

describe("DuplicatesPage", () => {
  it("renders grouped duplicate clusters, side-by-side comparison, and read-only curation actions", async () => {
    const user = userEvent.setup();
    const onOpenPhoto = vi.fn();
    const onFavoriteChanged = vi.fn();

    render(
      <DuplicatesPage
        onOpenPhoto={onOpenPhoto}
        onOpenScanPopup={vi.fn()}
        onFavoriteChanged={onFavoriteChanged}
        onNavigate={vi.fn()}
      />,
    );

    await waitFor(() => {
      expect(screen.getByText(/2 Identical Copies/i)).toBeInTheDocument();
    });

    expect(screen.getByText("D:\\Photos\\2026\\IMG_0001.JPG")).toBeInTheDocument();
    expect(screen.getByText("D:\\Photos\\Backup\\IMG_0001_copy.JPG")).toBeInTheDocument();
    expect(screen.getAllByText("Photos Drive").length).toBeGreaterThanOrEqual(1);

    const keepButtons = screen.getAllByRole("button", { name: /keep best copy/i });
    await user.click(keepButtons[0]);

    expect(tauriApi.toggleFavorite).toHaveBeenCalledWith(101);
    expect(onFavoriteChanged).toHaveBeenCalledWith("IMG_0001.JPG", true);
    await waitFor(() => {
      expect(screen.getByText(/kept \(starred\)/i)).toBeInTheDocument();
    });

    const revealButtons = screen.getAllByRole("button", { name: /show in explorer/i });
    await user.click(revealButtons[1]);
    expect(tauriApi.revealInExplorer).toHaveBeenCalledWith(
      "D:\\Photos\\Backup\\IMG_0001_copy.JPG",
    );

    const deleteButtons = screen.getAllByRole("button", {
      name: /^delete$/i,
    });
    await user.click(deleteButtons[1]);

    const dialog = screen.getByRole("dialog");
    await user.click(within(dialog).getByLabelText(/remove from app only/i));
    const confirmBtn = within(dialog).getByRole("button", {
      name: /^remove from app only$/i,
    });
    await user.click(confirmBtn);
    expect(tauriApi.moveDuplicateToRecycleBin).toHaveBeenCalledWith(102, false);

    await user.click(screen.getByRole("button", { name: /^export$/i }));
    await user.click(screen.getByRole("menuitem", { name: /pdf report/i }));
    expect(tauriApi.saveExportFile).toHaveBeenCalledWith(
      expect.objectContaining({
        extension: "pdf",
        mimeType: "application/pdf",
      }),
    );

    const sampleData = {
      totalGroups: 1,
      totalFiles: 2,
      totalBytes: 24_000_000,
      reclaimableBytes: 12_000_000,
      hasMore: false,
      rootBreakdown: [],
      groups: [],
    };
    const pdfBytes = buildDuplicatesPdfBytes(sampleData);
    const pdfText = new TextDecoder().decode(pdfBytes);
    expect(pdfText.startsWith("%PDF-1.4")).toBe(true);
    expect(pdfText.trimEnd().endsWith("%%EOF")).toBe(true);

    const xlsxBytes = buildDuplicatesXlsxBytes(sampleData);
    // ZIP/OOXML magic header "PK\x03\x04"
    expect(xlsxBytes[0]).toBe(0x50);
    expect(xlsxBytes[1]).toBe(0x4b);
  });
});
