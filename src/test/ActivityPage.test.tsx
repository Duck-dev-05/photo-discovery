import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { ActivityPage } from "../pages/ActivityPage";
import * as tauriApi from "../api/tauri";

vi.mock("../api/tauri", async () => {
  const actual =
    await vi.importActual<typeof import("../api/tauri")>("../api/tauri");
  return {
    ...actual,
    listActivityEvents: vi.fn(),
    listScanSessions: vi.fn(),
  };
});

const listActivityEventsMock = vi.mocked(tauriApi.listActivityEvents);
const listScanSessionsMock = vi.mocked(tauriApi.listScanSessions);

describe("ActivityPage", () => {
  beforeEach(() => {
    listActivityEventsMock.mockReset();
    listScanSessionsMock.mockReset();

    const nowSec = Math.floor(Date.now() / 1000);
    listActivityEventsMock.mockResolvedValue([
      {
        id: 1,
        sessionId: 10,
        kind: "scan_completed",
        message: "Sync completed: 37 new, 0 updated, 0 missing (37 total photos).",
        source: "E:\\Family\\Ninh Binh 2026",
        status: "success",
        createdAt: nowSec - 120,
      },
      {
        id: 2,
        sessionId: null,
        kind: "root_unavailable",
        message: "Drive F:\\ is currently unavailable.",
        source: "F:\\",
        status: "warning",
        createdAt: nowSec - 3600,
      },
    ]);

    listScanSessionsMock.mockResolvedValue([
      {
        id: 10,
        startedAt: nowSec - 125,
        finishedAt: nowSec - 120,
        durationSec: 5,
        status: "completed",
        scanMode: "initial",
        foldersScanned: 3,
        photosFound: 37,
        filesExamined: 40,
        imagesInserted: 37,
        imagesUpdated: 0,
        imagesMissing: 0,
        directoriesSkipped: 0,
        errorCount: 0,
        error: null,
      },
    ]);
  });

  it("renders Activity Analysis KPIs, switches to Scan History, and filters Feed from locations", async () => {
    const user = userEvent.setup();

    render(
      <ActivityPage
        scanStatus={tauriApi.IDLE_SCAN_STATUS}
        scanLogs={[]}
        isCancelling={false}
        lastScanAt={Math.floor(Date.now() / 1000) - 120}
        totalBytes={28_000_000}
        photoCount={37}
        onOpenScanPopup={vi.fn()}
        onNavigate={vi.fn()}
      />,
    );

    // Analysis tab is active by default with real KPI metrics
    await waitFor(() => {
      expect(screen.getByText("100%")).toBeInTheDocument();
    });
    expect(screen.getByText("+37")).toBeInTheDocument();
    expect(screen.getByText("Activity Trend")).toBeInTheDocument();
    expect(screen.getByText("Scan Mode Efficiency")).toBeInTheDocument();
    expect(screen.getByText("Most Active Locations")).toBeInTheDocument();

    // Switch to Scan History tab and verify session table row
    await user.click(screen.getByRole("tab", { name: /Scan History/i }));
    await waitFor(() => {
      expect(screen.getByText("Scan Session History")).toBeInTheDocument();
    });
    expect(screen.getByText("completed")).toBeInTheDocument();
    expect(screen.getByText("5s")).toBeInTheDocument();

    // Switch to Activity Feed via Event Breakdown "Warnings & Errors"
    await user.click(screen.getByRole("button", { name: /Warnings & Errors/i }));
    await waitFor(() => {
      expect(
        screen.getByText("Drive F:\\ is currently unavailable."),
      ).toBeInTheDocument();
    });
  });
});
