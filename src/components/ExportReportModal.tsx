import { useState } from "react";
import {
  formatAppError,
  listCatalogExportRows,
  saveExportFile,
} from "../api/tauri";
import type { LibraryMetadataFilter } from "../types";
import {
  buildCatalogPdfBytes,
  buildCatalogXlsxBytes,
} from "../utils/catalogExports";
import { CopyIcon, DownloadIcon } from "./Icons";
import { Button, Dialog, NoticeBanner } from "./ui";

export type ExportScope = "current" | "all" | "favorites" | "duplicates";
export type ExportFormat = "xlsx" | "pdf";

export interface ExportReportModalProps {
  open: boolean;
  onClose: () => void;
  currentViewContext?: {
    query?: string;
    filter?: string;
    metaFilter?: LibraryMetadataFilter | null;
    label: string;
  } | null;
}

export function ExportReportModal({
  open,
  onClose,
  currentViewContext = null,
}: ExportReportModalProps) {
  const [scope, setScope] = useState<ExportScope>(
    currentViewContext ? "current" : "all",
  );
  const [format, setFormat] = useState<ExportFormat>("xlsx");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const effectiveScope: ExportScope =
    scope === "current" && !currentViewContext ? "all" : scope;

  const fetchRows = async () => {
    return listCatalogExportRows({
      scope: effectiveScope,
      query: currentViewContext?.query,
      filter: currentViewContext?.filter,
      rootId: currentViewContext?.metaFilter?.rootId,
      folderId: currentViewContext?.metaFilter?.folderId,
      camera: currentViewContext?.metaFilter?.camera,
      lens: currentViewContext?.metaFilter?.lens,
      editingSoftware: currentViewContext?.metaFilter?.editingSoftware,
      hdrStatus: currentViewContext?.metaFilter?.hdrStatus,
      metadataStatus: currentViewContext?.metaFilter?.metadataStatus,
      dateFrom: currentViewContext?.metaFilter?.dateFrom,
      dateTo: currentViewContext?.metaFilter?.dateTo,
    });
  };

  const handleExport = async () => {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const rows = await fetchRows();
      if (rows.length === 0) {
        setError("No photos match the selected export scope.");
        return;
      }
      const stamp = new Date().toISOString().slice(0, 10);
      const scopeSlug = effectiveScope;
      const scopeLabel =
        effectiveScope === "current"
          ? currentViewContext?.label ?? "Current View"
          : effectiveScope === "favorites"
            ? "Favorites"
            : effectiveScope === "duplicates"
              ? "Duplicates"
              : "All Photos";

      const spec =
        format === "xlsx"
          ? {
              defaultName: `photo-discovery-${scopeSlug}-${stamp}.xlsx`,
              filterName: "Excel Workbook",
              extension: "xlsx",
              bytes: buildCatalogXlsxBytes(rows, scopeLabel),
              mimeType:
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
              label: "Excel (.xlsx)",
            }
          : {
              defaultName: `photo-discovery-${scopeSlug}-${stamp}.pdf`,
              filterName: "PDF Document",
              extension: "pdf",
              bytes: buildCatalogPdfBytes(rows, scopeLabel),
              mimeType: "application/pdf",
              label: "PDF (.pdf)",
            };

      const saved = await saveExportFile({
        defaultName: spec.defaultName,
        filterName: spec.filterName,
        extension: spec.extension,
        bytes: spec.bytes,
        mimeType: spec.mimeType,
      });
      if (saved) {
        setNotice(
          `Exported ${rows.length.toLocaleString()} photos to ${spec.label} (${saved}).`,
        );
      }
    } catch (err) {
      setError(formatAppError(err));
    } finally {
      setBusy(false);
    }
  };

  const handleCopyPaths = async () => {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const rows = await fetchRows();
      if (rows.length === 0) {
        setError("No photos match the selected export scope.");
        return;
      }
      await navigator.clipboard.writeText(rows.map((r) => r.path).join("\n"));
      setNotice(
        `Copied ${rows.length.toLocaleString()} file paths to the clipboard.`,
      );
    } catch (err) {
      setError(formatAppError(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      open={open}
      title="Export Catalog Report"
      description="Export read-only metadata tables or file path lists without touching your original photos."
      onClose={() => {
        if (!busy) {
          setError(null);
          setNotice(null);
          onClose();
        }
      }}
      footer={
        <>
          <Button
            variant="secondary"
            leadingIcon={<CopyIcon size={14} />}
            disabled={busy}
            onClick={() => void handleCopyPaths()}
          >
            Copy Paths
          </Button>
          <Button
            variant="secondary"
            disabled={busy}
            onClick={onClose}
          >
            Close
          </Button>
          <Button
            variant="primary"
            leadingIcon={<DownloadIcon size={14} />}
            disabled={busy}
            onClick={() => void handleExport()}
          >
            {busy ? "Exporting..." : "Export Report"}
          </Button>
        </>
      }
    >
      <div className="export-modal-body">
        {error && (
          <NoticeBanner
            tone="danger"
            title="Export failed"
            message={error}
            onDismiss={() => setError(null)}
          />
        )}
        {notice && (
          <NoticeBanner
            tone="info"
            title="Export complete"
            message={notice}
            onDismiss={() => setNotice(null)}
          />
        )}

        <div className="export-modal-section">
          <span className="export-modal-label">1. What to Export</span>
          <div className="delete-mode-options" role="radiogroup" aria-label="Export scope">
            {currentViewContext && (
              <label
                className={`delete-mode-card${effectiveScope === "current" ? " is-selected" : ""}`}
              >
                <input
                  type="radio"
                  name="export-scope"
                  value="current"
                  checked={effectiveScope === "current"}
                  onChange={() => setScope("current")}
                />
                <div className="delete-mode-copy">
                  <strong>Current Filtered View</strong>
                  <span>{currentViewContext.label}</span>
                </div>
              </label>
            )}
            <label
              className={`delete-mode-card${effectiveScope === "all" ? " is-selected" : ""}`}
            >
              <input
                type="radio"
                name="export-scope"
                value="all"
                checked={effectiveScope === "all"}
                onChange={() => setScope("all")}
              />
              <div className="delete-mode-copy">
                <strong>All Indexed Photos</strong>
                <span>Every photo currently indexed across all monitored folders.</span>
              </div>
            </label>
            <label
              className={`delete-mode-card${effectiveScope === "favorites" ? " is-selected" : ""}`}
            >
              <input
                type="radio"
                name="export-scope"
                value="favorites"
                checked={effectiveScope === "favorites"}
                onChange={() => setScope("favorites")}
              />
              <div className="delete-mode-copy">
                <strong>Favorites Only</strong>
                <span>Your starred / kept selections for client delivery or backup.</span>
              </div>
            </label>
            <label
              className={`delete-mode-card${effectiveScope === "duplicates" ? " is-selected" : ""}`}
            >
              <input
                type="radio"
                name="export-scope"
                value="duplicates"
                checked={effectiveScope === "duplicates"}
                onChange={() => setScope("duplicates")}
              />
              <div className="delete-mode-copy">
                <strong>Duplicate Photos</strong>
                <span>All exact BLAKE3 duplicate copies with paths and hashes.</span>
              </div>
            </label>
          </div>
        </div>

        <div className="export-modal-section">
          <span className="export-modal-label">2. File Format</span>
          <div className="export-format-grid" role="radiogroup" aria-label="Export format">
            {(
              [
                {
                  id: "xlsx",
                  title: "Excel (.xlsx)",
                  desc: "Spreadsheet workbook with clickable photo links",
                },
                {
                  id: "pdf",
                  title: "PDF (.pdf)",
                  desc: "Formatted report with clickable photo links",
                },
              ] as const
            ).map((opt) => (
              <label
                key={opt.id}
                className={`delete-mode-card${format === opt.id ? " is-selected" : ""}`}
              >
                <input
                  type="radio"
                  name="export-format"
                  value={opt.id}
                  checked={format === opt.id}
                  onChange={() => setFormat(opt.id)}
                />
                <div className="delete-mode-copy">
                  <strong>{opt.title}</strong>
                  <span>{opt.desc}</span>
                </div>
              </label>
            ))}
          </div>
        </div>
      </div>
    </Dialog>
  );
}
