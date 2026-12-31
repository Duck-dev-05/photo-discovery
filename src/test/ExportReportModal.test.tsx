import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { ExportReportModal } from "../components/ExportReportModal";
import * as tauriApi from "../api/tauri";
import { pathToFileUrl } from "../utils/catalogExports";

vi.mock("../api/tauri", async () => {
  const actual = await vi.importActual<typeof import("../api/tauri")>("../api/tauri");
  return {
    ...actual,
    listCatalogExportRows: vi.fn().mockResolvedValue([
      {
        id: 1,
        fileName: "IMG_001.JPG",
        path: "D:\\My Photos\\IMG 001.JPG",
        folderName: "My Photos",
        extension: "JPG",
        sizeBytes: 2_000_000,
        width: 4000,
        height: 3000,
        takenAt: 1770000000,
        modifiedAt: 1770000000,
        camera: "Sony ILCE-7M3",
        lens: "FE 35mm",
        editingSoftware: null,
        metadataStatus: "complete",
        favorite: true,
        contentHash: "hash_123",
      },
    ]),
    saveExportFile: vi.fn().mockResolvedValue("D:\\Exports\\report.pdf"),
  };
});

describe("ExportReportModal", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("shows only Excel and PDF format options (no CSV, JSON, or Text)", () => {
    render(
      <ExportReportModal
        open={true}
        onClose={vi.fn()}
        currentViewContext={{ label: "Favorites (1 photo)", filter: "favorites" }}
      />,
    );

    expect(screen.getByLabelText(/excel \(\.xlsx\)/i)).toBeInTheDocument();
    expect(screen.getByLabelText(/pdf \(\.pdf\)/i)).toBeInTheDocument();
    expect(screen.queryByLabelText(/csv/i)).not.toBeInTheDocument();
    expect(screen.queryByLabelText(/json/i)).not.toBeInTheDocument();
    expect(screen.queryByLabelText(/text \(\.txt\)/i)).not.toBeInTheDocument();
  });

  it("exports Excel (.xlsx) with clickable file:// hyperlinks for each photo", async () => {
    const user = userEvent.setup();
    render(
      <ExportReportModal
        open={true}
        onClose={vi.fn()}
        currentViewContext={{ label: "Favorites (1 photo)", filter: "favorites" }}
      />,
    );

    await user.click(screen.getByRole("button", { name: /export report/i }));

    await waitFor(() => {
      expect(tauriApi.saveExportFile).toHaveBeenCalledWith(
        expect.objectContaining({ extension: "xlsx" }),
      );
    });

    const callArg = vi.mocked(tauriApi.saveExportFile).mock.calls[0][0];
    const text = new TextDecoder().decode(callArg.bytes);
    expect(text).toContain("xl/worksheets/_rels/sheet1.xml.rels");
    expect(text).toContain('TargetMode="External"');
    expect(text).toContain("file:///D:/My%20Photos/IMG%20001.JPG");
  });

  it("exports PDF (.pdf) with clickable file:// link annotations for each photo", async () => {
    const user = userEvent.setup();
    render(
      <ExportReportModal
        open={true}
        onClose={vi.fn()}
        currentViewContext={{ label: "Favorites (1 photo)", filter: "favorites" }}
      />,
    );

    await user.click(screen.getByLabelText(/pdf \(\.pdf\)/i));
    await user.click(screen.getByRole("button", { name: /export report/i }));

    await waitFor(() => {
      expect(tauriApi.listCatalogExportRows).toHaveBeenCalledWith(
        expect.objectContaining({ scope: "current", filter: "favorites" }),
      );
      expect(tauriApi.saveExportFile).toHaveBeenCalledWith(
        expect.objectContaining({
          extension: "pdf",
          mimeType: "application/pdf",
        }),
      );
    });

    const callArg = vi.mocked(tauriApi.saveExportFile).mock.calls[0][0];
    const text = new TextDecoder().decode(callArg.bytes);
    expect(text.startsWith("%PDF-1.4\n")).toBe(true);
    expect(text).toContain("/Subtype /Link");
    expect(text).toContain("/URI (file:///D:/My%20Photos/IMG%20001.JPG)");
  });

  it("converts Windows, UNC, and POSIX paths to valid file:// URLs", () => {
    expect(pathToFileUrl("D:\\Photos\\Trip #1\\IMG 01.JPG")).toBe(
      "file:///D:/Photos/Trip%20%231/IMG%2001.JPG",
    );
    expect(pathToFileUrl("\\\\nas\\photos\\a b.jpg")).toBe(
      "file://nas/photos/a%20b.jpg",
    );
    expect(pathToFileUrl("/Users/me/My Photos/img.png")).toBe(
      "file:///Users/me/My%20Photos/img.png",
    );
  });
});
