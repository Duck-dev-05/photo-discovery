import { formatBytes } from "../api/tauri";
import type { DuplicateGroupsResponse } from "../types";

/**
 * Normalize Unicode text to clean printable ASCII/WinAnsi for PDF Type1 Helvetica
 * so international filenames (e.g. Vietnamese) remain readable without mojibake.
 */
function sanitizePdfText(raw: string): string {
  const normalized = raw
    .replace(/đ/g, "d")
    .replace(/Đ/g, "D")
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "");

  let out = "";
  for (let i = 0; i < normalized.length; i += 1) {
    const code = normalized.charCodeAt(i);
    if (code >= 32 && code <= 126) {
      out += normalized[i];
    } else if (code === 9) {
      out += " ";
    } else {
      out += "?";
    }
  }
  return out;
}

function pdfEscape(text: string): string {
  return sanitizePdfText(text)
    .replace(/\\/g, "\\\\")
    .replace(/\(/g, "\\(")
    .replace(/\)/g, "\\)");
}

function wrapText(text: string, maxChars: number): string[] {
  const clean = sanitizePdfText(text);
  if (clean.length <= maxChars) return [clean];
  const lines: string[] = [];
  let remaining = clean;
  while (remaining.length > maxChars) {
    lines.push(remaining.slice(0, maxChars));
    remaining = remaining.slice(maxChars);
  }
  if (remaining.length > 0) {
    lines.push(remaining);
  }
  return lines;
}

function formatDateShort(ts: number | null): string {
  if (!ts) return "Unknown";
  return new Date(ts * 1000).toLocaleDateString("en-US", {
    year: "numeric",
    month: "short",
    day: "numeric",
  });
}

interface TextOp {
  font: "F1" | "F2"; // F1 = Helvetica, F2 = Helvetica-Bold
  size: number;
  x: number;
  y: number;
  color: [number, number, number];
  text: string;
}

interface RectOp {
  x: number;
  y: number;
  w: number;
  h: number;
  fill?: [number, number, number];
  stroke?: [number, number, number];
}

interface LineOp {
  x1: number;
  y1: number;
  x2: number;
  y2: number;
  color: [number, number, number];
  width?: number;
}

type DrawOp =
  | { kind: "text"; op: TextOp }
  | { kind: "rect"; op: RectOp }
  | { kind: "line"; op: LineOp };

const PAGE_W = 595.28; // A4 portrait width (pt)
const PAGE_H = 841.89; // A4 portrait height (pt)
const MARGIN_X = 40;
const CONTENT_W = PAGE_W - MARGIN_X * 2;
const TOP_Y = PAGE_H - 44;
const BOTTOM_Y = 48;

/**
 * Generate a clean, multi-page PDF 1.4 binary report for duplicate photo clusters.
 */
export function buildDuplicatesPdfBytes(
  data: DuplicateGroupsResponse,
): Uint8Array {
  const pages: DrawOp[][] = [];
  let currentOps: DrawOp[] = [];
  let cursorY = TOP_Y;

  const newPage = () => {
    if (currentOps.length > 0) {
      pages.push(currentOps);
    }
    currentOps = [];
    cursorY = TOP_Y;
  };

  const ensureSpace = (neededHeight: number) => {
    if (cursorY - neededHeight < BOTTOM_Y) {
      newPage();
    }
  };

  const addText = (
    text: string,
    x: number,
    y: number,
    size: number,
    font: "F1" | "F2" = "F1",
    color: [number, number, number] = [0.06, 0.09, 0.16],
  ) => {
    currentOps.push({ kind: "text", op: { font, size, x, y, color, text } });
  };

  const addRect = (
    x: number,
    y: number,
    w: number,
    h: number,
    fill?: [number, number, number],
    stroke?: [number, number, number],
  ) => {
    currentOps.push({ kind: "rect", op: { x, y, w, h, fill, stroke } });
  };

  const addLine = (
    x1: number,
    y1: number,
    x2: number,
    y2: number,
    color: [number, number, number] = [0.85, 0.88, 0.93],
    width = 0.75,
  ) => {
    currentOps.push({ kind: "line", op: { x1, y1, x2, y2, color, width } });
  };

  // --- Title Banner ---
  const exportedStr = new Date().toLocaleString("en-US", {
    year: "numeric",
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });

  addText("Photo Discovery - Duplicates Review Report", MARGIN_X, cursorY, 17, "F2", [0.06, 0.09, 0.16]);
  cursorY -= 16;
  addText(`Generated ${exportedStr}  |  Exact BLAKE3 Content-Hash Clusters`, MARGIN_X, cursorY, 9.5, "F1", [0.35, 0.42, 0.52]);
  cursorY -= 16;

  // --- Summary Strip ---
  const summaryH = 44;
  addRect(MARGIN_X, cursorY - summaryH, CONTENT_W, summaryH, [0.95, 0.97, 1.0], [0.82, 0.87, 0.95]);
  const colW = CONTENT_W / 4;
  const metrics = [
    { label: "Duplicate Clusters", val: data.totalGroups.toLocaleString() },
    { label: "Duplicate Files", val: data.totalFiles.toLocaleString() },
    { label: "Combined Size", val: formatBytes(data.totalBytes) },
    { label: "Reclaimable Space", val: formatBytes(data.reclaimableBytes) },
  ];
  metrics.forEach((m, idx) => {
    const mx = MARGIN_X + idx * colW + 12;
    addText(m.label, mx, cursorY - 15, 8.5, "F1", [0.38, 0.44, 0.55]);
    addText(
      m.val,
      mx,
      cursorY - 32,
      12.5,
      "F2",
      idx === 3 ? [0.76, 0.42, 0.04] : [0.06, 0.09, 0.16],
    );
  });
  cursorY -= summaryH + 18;

  // --- Per-Location Breakdown ---
  if (data.rootBreakdown.length > 0) {
    ensureSpace(30 + data.rootBreakdown.length * 16);
    addText("Affected Locations", MARGIN_X, cursorY, 11.5, "F2");
    cursorY -= 14;
    for (const root of data.rootBreakdown) {
      ensureSpace(16);
      const line = `${root.rootLabel} (${root.rootPath}) - ${root.copyCount} copies across ${root.groupCount} clusters (${formatBytes(root.totalBytes)})`;
      for (const wrapped of wrapText(line, 96)) {
        addText(wrapped, MARGIN_X + 6, cursorY, 9, "F1", [0.22, 0.28, 0.38]);
        cursorY -= 12;
      }
    }
    cursorY -= 8;
  }

  // --- Duplicate Clusters ---
  addText(
    `Duplicate Clusters (${data.groups.length} included)`,
    MARGIN_X,
    cursorY,
    12,
    "F2",
  );
  cursorY -= 14;

  data.groups.forEach((group, groupIdx) => {
    const headerHeight = 32;
    ensureSpace(headerHeight + 44);

    // Cluster header box
    addRect(
      MARGIN_X,
      cursorY - headerHeight,
      CONTENT_W,
      headerHeight,
      [0.96, 0.97, 0.98],
      [0.84, 0.87, 0.92],
    );
    const leadName = group.items[0]?.fileName ?? `Cluster #${groupIdx + 1}`;
    const clusterTitle = `Cluster #${groupIdx + 1}: ${leadName}  (${group.copyCount} copies, ${formatBytes(group.fileSizeBytes)} each, Save ${formatBytes(group.reclaimableBytes)})`;
    addText(
      wrapText(clusterTitle, 88)[0],
      MARGIN_X + 8,
      cursorY - 13,
      9.5,
      "F2",
      [0.06, 0.09, 0.16],
    );
    addText(
      `BLAKE3: ${group.contentHash}`,
      MARGIN_X + 8,
      cursorY - 25,
      7.5,
      "F1",
      [0.42, 0.48, 0.58],
    );
    cursorY -= headerHeight + 8;

    group.items.forEach((item, copyIdx) => {
      const pathLines = wrapText(item.path, 92);
      const rowHeight = 14 + pathLines.length * 10.5 + 6;
      ensureSpace(rowHeight);

      const statusLabel = item.favorite ? "[KEPT / FAVORITE]" : "[Copy]";
      const dims =
        item.width && item.height ? `${item.width}x${item.height}` : item.extension;
      const topLine = `#${copyIdx + 1}  ${item.fileName}   |   ${dims}   |   Modified: ${formatDateShort(item.modifiedAt)}   |   ${statusLabel}`;
      addText(
        wrapText(topLine, 94)[0],
        MARGIN_X + 10,
        cursorY,
        8.8,
        item.favorite ? "F2" : "F1",
        item.favorite ? [0.09, 0.52, 0.25] : [0.12, 0.16, 0.24],
      );
      cursorY -= 11;

      for (const pl of pathLines) {
        addText(pl, MARGIN_X + 18, cursorY, 8, "F1", [0.35, 0.42, 0.52]);
        cursorY -= 10.5;
      }
      cursorY -= 4;
    });

    addLine(MARGIN_X, cursorY, PAGE_W - MARGIN_X, cursorY);
    cursorY -= 10;
  });

  if (currentOps.length > 0 || pages.length === 0) {
    pages.push(currentOps);
  }

  // Add page footers to every page
  const totalPages = pages.length;
  pages.forEach((ops, idx) => {
    ops.push({
      kind: "line",
      op: {
        x1: MARGIN_X,
        y1: 34,
        x2: PAGE_W - MARGIN_X,
        y2: 34,
        color: [0.86, 0.89, 0.94],
        width: 0.5,
      },
    });
    ops.push({
      kind: "text",
      op: {
        font: "F1",
        size: 8,
        x: MARGIN_X,
        y: 22,
        color: [0.45, 0.5, 0.58],
        text: "Photo Discovery Local Catalog Report",
      },
    });
    ops.push({
      kind: "text",
      op: {
        font: "F1",
        size: 8,
        x: PAGE_W - MARGIN_X - 54,
        y: 22,
        color: [0.45, 0.5, 0.58],
        text: `Page ${idx + 1} of ${totalPages}`,
      },
    });
  });

  // Serialize PDF 1.4 objects
  // Object 1: Catalog, 2: Pages, 3: Helvetica, 4: Helvetica-Bold
  // For each page i: content stream = 5 + i*2, page obj = 6 + i*2
  const objects: string[] = [];
  const pageObjIds: number[] = [];

  for (let i = 0; i < pages.length; i += 1) {
    pageObjIds.push(6 + i * 2);
  }

  objects.push("1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");
  objects.push(
    `2 0 obj\n<< /Type /Pages /Kids [${pageObjIds.map((id) => `${id} 0 R`).join(" ")}] /Count ${pages.length} >>\nendobj\n`,
  );
  objects.push(
    "3 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>\nendobj\n",
  );
  objects.push(
    "4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>\nendobj\n",
  );

  for (let i = 0; i < pages.length; i += 1) {
    const streamLines: string[] = [];
    for (const item of pages[i]) {
      if (item.kind === "rect") {
        const { x, y, w, h, fill, stroke } = item.op;
        streamLines.push("q");
        if (fill) {
          streamLines.push(`${fill[0].toFixed(3)} ${fill[1].toFixed(3)} ${fill[2].toFixed(3)} rg`);
        }
        if (stroke) {
          streamLines.push(`${stroke[0].toFixed(3)} ${stroke[1].toFixed(3)} ${stroke[2].toFixed(3)} RG 0.6 w`);
        }
        streamLines.push(`${x.toFixed(2)} ${y.toFixed(2)} ${w.toFixed(2)} ${h.toFixed(2)} re`);
        if (fill && stroke) {
          streamLines.push("B");
        } else if (fill) {
          streamLines.push("f");
        } else {
          streamLines.push("S");
        }
        streamLines.push("Q");
      } else if (item.kind === "line") {
        const { x1, y1, x2, y2, color, width = 0.75 } = item.op;
        streamLines.push(
          `q ${color[0].toFixed(3)} ${color[1].toFixed(3)} ${color[2].toFixed(3)} RG ${width.toFixed(2)} w ${x1.toFixed(2)} ${y1.toFixed(2)} m ${x2.toFixed(2)} ${y2.toFixed(2)} l S Q`,
        );
      } else {
        const { font, size, x, y, color, text } = item.op;
        streamLines.push(
          `BT /${font} ${size.toFixed(2)} Tf ${color[0].toFixed(3)} ${color[1].toFixed(3)} ${color[2].toFixed(3)} rg ${x.toFixed(2)} ${y.toFixed(2)} Td (${pdfEscape(text)}) Tj ET`,
        );
      }
    }
    const streamBody = streamLines.join("\n");
    const contentId = 5 + i * 2;
    const pageId = 6 + i * 2;
    objects.push(
      `${contentId} 0 obj\n<< /Length ${streamBody.length} >>\nstream\n${streamBody}\nendstream\nendobj\n`,
    );
    objects.push(
      `${pageId} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 ${PAGE_W.toFixed(2)} ${PAGE_H.toFixed(2)}] /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> /Contents ${contentId} 0 R >>\nendobj\n`,
    );
  }

  let pdf = "%PDF-1.4\n";
  const offsets: number[] = [0];
  for (const obj of objects) {
    offsets.push(pdf.length);
    pdf += obj;
  }
  const xrefOffset = pdf.length;
  pdf += `xref\n0 ${objects.length + 1}\n`;
  pdf += "0000000000 65535 f \n";
  for (let i = 1; i < offsets.length; i += 1) {
    pdf += `${String(offsets[i]).padStart(10, "0")} 00000 n \n`;
  }
  pdf += `trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${xrefOffset}\n%%EOF\n`;

  const bytes = new Uint8Array(pdf.length);
  for (let i = 0; i < pdf.length; i += 1) {
    bytes[i] = pdf.charCodeAt(i) & 0xff;
  }
  return bytes;
}
