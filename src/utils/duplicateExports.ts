import { formatBytes } from "../api/tauri";
import type { DuplicateGroupsResponse } from "../types";

function xmlEscape(value: string): string {
  return value
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&apos;");
}

function htmlEscape(value: string): string {
  return value
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function formatDateIso(ts: number | null): string {
  if (!ts) return "";
  return new Date(ts * 1000).toISOString().replace("T", " ").slice(0, 16);
}

// --- Minimal ZIP (store, method 0) builder for valid OOXML .xlsx files ---

const CRC32_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let i = 0; i < 256; i += 1) {
    let c = i;
    for (let j = 0; j < 8; j += 1) {
      c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    }
    table[i] = c >>> 0;
  }
  return table;
})();

function crc32(bytes: Uint8Array): number {
  let crc = 0xffffffff;
  for (let i = 0; i < bytes.length; i += 1) {
    crc = CRC32_TABLE[(crc ^ bytes[i]) & 0xff] ^ (crc >>> 8);
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function buildZipStore(files: { name: string; content: string }[]): Uint8Array {
  const encoder = new TextEncoder();
  const localParts: Uint8Array[] = [];
  const centralParts: Uint8Array[] = [];
  let offset = 0;

  for (const file of files) {
    const nameBytes = encoder.encode(file.name);
    const dataBytes = encoder.encode(file.content);
    const checksum = crc32(dataBytes);

    // Local file header (30 bytes + name)
    const localHeader = new Uint8Array(30 + nameBytes.length);
    const lv = new DataView(localHeader.buffer);
    lv.setUint32(0, 0x04034b50, true); // signature
    lv.setUint16(4, 20, true); // version needed
    lv.setUint16(6, 0x0800, true); // UTF-8 flag
    lv.setUint16(8, 0, true); // compression: store
    lv.setUint16(10, 0, true); // mod time
    lv.setUint16(12, 0, true); // mod date
    lv.setUint32(14, checksum, true);
    lv.setUint32(18, dataBytes.length, true);
    lv.setUint32(22, dataBytes.length, true);
    lv.setUint16(26, nameBytes.length, true);
    lv.setUint16(28, 0, true);
    localHeader.set(nameBytes, 30);

    localParts.push(localHeader, dataBytes);

    // Central directory header (46 bytes + name)
    const centralHeader = new Uint8Array(46 + nameBytes.length);
    const cv = new DataView(centralHeader.buffer);
    cv.setUint32(0, 0x02014b50, true);
    cv.setUint16(4, 20, true);
    cv.setUint16(6, 20, true);
    cv.setUint16(8, 0x0800, true);
    cv.setUint16(10, 0, true);
    cv.setUint16(12, 0, true);
    cv.setUint16(14, 0, true);
    cv.setUint32(16, checksum, true);
    cv.setUint32(20, dataBytes.length, true);
    cv.setUint32(24, dataBytes.length, true);
    cv.setUint16(28, nameBytes.length, true);
    cv.setUint16(30, 0, true);
    cv.setUint16(32, 0, true);
    cv.setUint16(34, 0, true);
    cv.setUint16(36, 0, true);
    cv.setUint32(38, 0, true);
    cv.setUint32(42, offset, true);
    centralHeader.set(nameBytes, 46);
    centralParts.push(centralHeader);

    offset += localHeader.length + dataBytes.length;
  }

  const centralSize = centralParts.reduce((s, p) => s + p.length, 0);
  const eocd = new Uint8Array(22);
  const ev = new DataView(eocd.buffer);
  ev.setUint32(0, 0x06054b50, true);
  ev.setUint16(4, 0, true);
  ev.setUint16(6, 0, true);
  ev.setUint16(8, files.length, true);
  ev.setUint16(10, files.length, true);
  ev.setUint32(12, centralSize, true);
  ev.setUint32(16, offset, true);
  ev.setUint16(20, 0, true);

  const totalLen = offset + centralSize + eocd.length;
  const result = new Uint8Array(totalLen);
  let pos = 0;
  for (const p of localParts) {
    result.set(p, pos);
    pos += p.length;
  }
  for (const p of centralParts) {
    result.set(p, pos);
    pos += p.length;
  }
  result.set(eocd, pos);
  return result;
}

function colRef(colIdx: number, rowIdx: number): string {
  let name = "";
  let n = colIdx + 1;
  while (n > 0) {
    const rem = (n - 1) % 26;
    name = String.fromCharCode(65 + rem) + name;
    n = Math.floor((n - 1) / 26);
  }
  return `${name}${rowIdx}`;
}

function xlsxStrCell(colIdx: number, rowIdx: number, value: string, style = 0): string {
  return `<c r="${colRef(colIdx, rowIdx)}" t="inlineStr" s="${style}"><is><t>${xmlEscape(value)}</t></is></c>`;
}

function xlsxNumCell(colIdx: number, rowIdx: number, value: number, style = 0): string {
  return `<c r="${colRef(colIdx, rowIdx)}" s="${style}"><v>${value}</v></c>`;
}

/**
 * Generate a native Microsoft Excel (.xlsx) workbook with all duplicate clusters.
 */
export function buildDuplicatesXlsxBytes(
  data: DuplicateGroupsResponse,
): Uint8Array {
  const headers = [
    "Cluster #",
    "Copies",
    "Reclaimable (Bytes)",
    "File Name",
    "Full Path",
    "Location",
    "Folder",
    "Size (Bytes)",
    "Dimensions",
    "Camera",
    "Editing Software",
    "Modified",
    "Status",
    "BLAKE3 Hash",
  ];

  const sheetRows: string[] = [];
  sheetRows.push(
    `<row r="1">${headers.map((h, c) => xlsxStrCell(c, 1, h, 1)).join("")}</row>`,
  );

  let rowIdx = 2;
  data.groups.forEach((group, groupIdx) => {
    for (const item of group.items) {
      const dims =
        item.width && item.height ? `${item.width}x${item.height}` : item.extension;
      const cells = [
        xlsxNumCell(0, rowIdx, groupIdx + 1),
        xlsxNumCell(1, rowIdx, group.copyCount),
        xlsxNumCell(2, rowIdx, group.reclaimableBytes),
        xlsxStrCell(3, rowIdx, item.fileName),
        xlsxStrCell(4, rowIdx, item.path),
        xlsxStrCell(5, rowIdx, item.rootLabel),
        xlsxStrCell(6, rowIdx, item.folderName),
        xlsxNumCell(7, rowIdx, item.sizeBytes),
        xlsxStrCell(8, rowIdx, dims),
        xlsxStrCell(9, rowIdx, item.camera ?? ""),
        xlsxStrCell(10, rowIdx, item.editingSoftware ?? ""),
        xlsxStrCell(11, rowIdx, formatDateIso(item.modifiedAt)),
        xlsxStrCell(12, rowIdx, item.favorite ? "Kept / Favorite" : "Duplicate Copy"),
        xlsxStrCell(13, rowIdx, group.contentHash),
      ];
      sheetRows.push(`<row r="${rowIdx}">${cells.join("")}</row>`);
      rowIdx += 1;
    }
  });

  const contentTypes = `<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>
</Types>`;

  const rootRels = `<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>`;

  const workbook = `<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="Duplicates Report" sheetId="1" r:id="rId1"/>
  </sheets>
</workbook>`;

  const workbookRels = `<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>`;

  const styles = `<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <fonts count="2">
    <font><sz val="11"/><name val="Segoe UI"/></font>
    <font><b/><sz val="11"/><name val="Segoe UI"/></font>
  </fonts>
  <fills count="2">
    <fill><patternFill patternType="none"/></fill>
    <fill><patternFill patternType="solid"><fgColor rgb="FFE8F0FE"/></patternFill></fill>
  </fills>
  <borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders>
  <cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>
  <cellXfs count="2">
    <xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>
    <xf numFmtId="0" fontId="1" fillId="1" borderId="0" xfId="0" applyFont="1" applyFill="1"/>
  </cellXfs>
</styleSheet>`;

  const sheet1 = `<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <cols>
    <col min="1" max="1" width="11" customWidth="1"/>
    <col min="2" max="2" width="9" customWidth="1"/>
    <col min="3" max="3" width="18" customWidth="1"/>
    <col min="4" max="4" width="24" customWidth="1"/>
    <col min="5" max="5" width="52" customWidth="1"/>
    <col min="6" max="6" width="16" customWidth="1"/>
    <col min="7" max="7" width="18" customWidth="1"/>
    <col min="8" max="8" width="14" customWidth="1"/>
    <col min="9" max="9" width="14" customWidth="1"/>
    <col min="10" max="10" width="20" customWidth="1"/>
    <col min="11" max="11" width="22" customWidth="1"/>
    <col min="12" max="12" width="18" customWidth="1"/>
    <col min="13" max="13" width="16" customWidth="1"/>
    <col min="14" max="14" width="36" customWidth="1"/>
  </cols>
  <sheetData>${sheetRows.join("")}</sheetData>
</worksheet>`;

  return buildZipStore([
    { name: "[Content_Types].xml", content: contentTypes },
    { name: "_rels/.rels", content: rootRels },
    { name: "xl/workbook.xml", content: workbook },
    { name: "xl/_rels/workbook.xml.rels", content: workbookRels },
    { name: "xl/styles.xml", content: styles },
    { name: "xl/worksheets/sheet1.xml", content: sheet1 },
  ]);
}

/**
 * Generate a clean, self-contained HTML report for browser viewing or printing.
 */
export function buildDuplicatesHtmlBytes(
  data: DuplicateGroupsResponse,
): Uint8Array {
  const generatedAt = new Date().toLocaleString();
  const groupCards = data.groups
    .map((group, idx) => {
      const lead = group.items[0]?.fileName ?? `Cluster #${idx + 1}`;
      const rows = group.items
        .map((item, copyIdx) => {
          const dims =
            item.width && item.height
              ? `${item.width.toLocaleString()} × ${item.height.toLocaleString()}`
              : item.extension;
          return `<tr>
            <td>#${copyIdx + 1}</td>
            <td><strong>${htmlEscape(item.fileName)}</strong></td>
            <td class="mono">${htmlEscape(item.path)}</td>
            <td>${htmlEscape(item.rootLabel)}</td>
            <td>${htmlEscape(dims)}</td>
            <td>${htmlEscape(formatDateIso(item.modifiedAt) || "Unknown")}</td>
            <td>${item.favorite ? '<span class="badge kept">★ Kept</span>' : '<span class="badge">Copy</span>'}</td>
          </tr>`;
        })
        .join("");

      return `<section class="cluster">
        <div class="cluster-head">
          <div>
            <h2>Cluster #${idx + 1}: ${htmlEscape(lead)}</h2>
            <p class="hash">BLAKE3: ${htmlEscape(group.contentHash)}</p>
          </div>
          <div class="cluster-meta">
            <span>${group.copyCount} copies</span>
            <span>${htmlEscape(formatBytes(group.fileSizeBytes))} each</span>
            <span class="warn">Save ${htmlEscape(formatBytes(group.reclaimableBytes))}</span>
          </div>
        </div>
        <table>
          <thead>
            <tr>
              <th>#</th>
              <th>File</th>
              <th>Path</th>
              <th>Location</th>
              <th>Dimensions</th>
              <th>Modified</th>
              <th>Status</th>
            </tr>
          </thead>
          <tbody>${rows}</tbody>
        </table>
      </section>`;
    })
    .join("");

  const html = `<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8" />
<title>Photo Discovery — Duplicates Review Report</title>
<style>
  body { font-family: "Segoe UI", system-ui, sans-serif; margin: 0; padding: 28px; background: #f6f8fc; color: #0f172a; }
  .wrap { max-width: 1120px; margin: 0 auto; }
  h1 { margin: 0 0 4px; font-size: 22px; }
  .sub { margin: 0 0 20px; color: #475569; font-size: 13px; }
  .summary { display: grid; grid-template-columns: repeat(4, 1fr); gap: 12px; margin-bottom: 22px; }
  .kpi { background: #fff; border: 1px solid #e2e8f0; border-radius: 10px; padding: 12px 14px; }
  .kpi span { display: block; font-size: 12px; color: #64748b; }
  .kpi strong { font-size: 20px; }
  .kpi.warn strong { color: #b45309; }
  .cluster { background: #fff; border: 1px solid #e2e8f0; border-radius: 12px; margin-bottom: 16px; overflow: hidden; }
  .cluster-head { display: flex; justify-content: space-between; align-items: center; gap: 12px; padding: 12px 16px; background: #f8fafc; border-bottom: 1px solid #e2e8f0; flex-wrap: wrap; }
  .cluster-head h2 { margin: 0; font-size: 15px; }
  .hash { margin: 2px 0 0; font-family: Consolas, monospace; font-size: 11px; color: #64748b; word-break: break-all; }
  .cluster-meta { display: flex; gap: 10px; font-size: 12.5px; color: #334155; font-weight: 600; }
  .cluster-meta .warn { color: #b45309; }
  table { width: 100%; border-collapse: collapse; font-size: 12.5px; }
  th, td { text-align: left; padding: 8px 12px; border-bottom: 1px solid #f1f5f9; vertical-align: top; }
  th { font-size: 11.5px; color: #64748b; font-weight: 600; }
  .mono { font-family: Consolas, monospace; font-size: 11.5px; word-break: break-all; }
  .badge { display: inline-block; padding: 2px 8px; border-radius: 999px; font-size: 11px; background: #f1f5f9; color: #475569; font-weight: 600; }
  .badge.kept { background: #dcfce7; color: #15803d; }
</style>
</head>
<body>
  <div class="wrap">
    <h1>Photo Discovery — Duplicates Review Report</h1>
    <p class="sub">Generated ${htmlEscape(generatedAt)}</p>
    <div class="summary">
      <div class="kpi"><span>Duplicate Clusters</span><strong>${data.totalGroups.toLocaleString()}</strong></div>
      <div class="kpi"><span>Duplicate Files</span><strong>${data.totalFiles.toLocaleString()}</strong></div>
      <div class="kpi"><span>Combined Footprint</span><strong>${htmlEscape(formatBytes(data.totalBytes))}</strong></div>
      <div class="kpi warn"><span>Reclaimable Space</span><strong>${htmlEscape(formatBytes(data.reclaimableBytes))}</strong></div>
    </div>
    ${groupCards}
  </div>
</body>
</html>`;

  return new TextEncoder().encode(html);
}

/**
 * Generate a clean Plain Text (.txt) report of duplicate clusters and file paths.
 */
export function buildDuplicatesTxtBytes(
  data: DuplicateGroupsResponse,
): Uint8Array {
  const lines: string[] = [
    "PHOTO DISCOVERY - DUPLICATES REVIEW REPORT",
    `Generated: ${new Date().toLocaleString()}`,
    `Clusters: ${data.totalGroups.toLocaleString()} | Files: ${data.totalFiles.toLocaleString()} | Reclaimable: ${formatBytes(data.reclaimableBytes)}`,
    "=".repeat(72),
    "",
  ];

  data.groups.forEach((group, idx) => {
    const lead = group.items[0]?.fileName ?? `Cluster #${idx + 1}`;
    lines.push(
      `[Cluster #${idx + 1}] ${lead} — ${group.copyCount} copies (${formatBytes(group.fileSizeBytes)} each, Save ${formatBytes(group.reclaimableBytes)})`,
    );
    lines.push(`Hash: ${group.contentHash}`);
    group.items.forEach((item, copyIdx) => {
      const tag = item.favorite ? "[KEPT]" : "[COPY]";
      lines.push(`  ${copyIdx + 1}. ${tag} ${item.path}`);
    });
    lines.push("");
  });

  return new TextEncoder().encode(lines.join("\r\n"));
}
