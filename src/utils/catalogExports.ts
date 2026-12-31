import { formatBytes } from "../api/tauri";
import type { CatalogExportRow } from "../types";

function xmlEscape(value: string): string {
  return value
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&apos;");
}

function formatIso(ts: number | null): string {
  if (!ts) return "";
  return new Date(ts * 1000).toISOString().replace("T", " ").slice(0, 19);
}

/**
 * Convert a local Windows, UNC, or POSIX file path into a standards-compliant
 * `file://` URI so Excel and PDF viewers can open the photo on click.
 */
export function pathToFileUrl(filePath: string): string {
  const normalized = filePath.replace(/\\/g, "/").trim();
  if (!normalized) return "";

  const encodeSegments = (raw: string) =>
    raw
      .split("/")
      .map((seg, idx) => {
        if (idx === 0 && /^[A-Za-z]:$/.test(seg)) {
          return seg;
        }
        return encodeURIComponent(seg);
      })
      .join("/");

  // UNC path: \\server\share\path -> file://server/share/path
  if (normalized.startsWith("//")) {
    const rest = normalized.slice(2);
    const slashIdx = rest.indexOf("/");
    if (slashIdx === -1) {
      return `file://${encodeURIComponent(rest)}`;
    }
    const host = rest.slice(0, slashIdx);
    const pathPart = rest.slice(slashIdx + 1);
    return `file://${host}/${encodeSegments(pathPart)}`;
  }

  // Windows drive path: D:/Photos/IMG_001.JPG -> file:///D:/Photos/IMG_001.JPG
  if (/^[A-Za-z]:\//.test(normalized)) {
    return `file:///${encodeSegments(normalized)}`;
  }

  // POSIX absolute path: /Users/me/photo.jpg -> file:///Users/me/photo.jpg
  if (normalized.startsWith("/")) {
    return `file://${encodeSegments(normalized)}`;
  }

  return `file:///${encodeSegments(normalized)}`;
}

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

    const localHeader = new Uint8Array(30 + nameBytes.length);
    const lv = new DataView(localHeader.buffer);
    lv.setUint32(0, 0x04034b50, true);
    lv.setUint16(4, 20, true);
    lv.setUint16(6, 0x0800, true);
    lv.setUint16(8, 0, true);
    lv.setUint32(14, checksum, true);
    lv.setUint32(18, dataBytes.length, true);
    lv.setUint32(22, dataBytes.length, true);
    lv.setUint16(26, nameBytes.length, true);
    localHeader.set(nameBytes, 30);
    localParts.push(localHeader, dataBytes);

    const centralHeader = new Uint8Array(46 + nameBytes.length);
    const cv = new DataView(centralHeader.buffer);
    cv.setUint32(0, 0x02014b50, true);
    cv.setUint16(4, 20, true);
    cv.setUint16(6, 20, true);
    cv.setUint16(8, 0x0800, true);
    cv.setUint32(16, checksum, true);
    cv.setUint32(20, dataBytes.length, true);
    cv.setUint32(24, dataBytes.length, true);
    cv.setUint16(28, nameBytes.length, true);
    cv.setUint32(42, offset, true);
    centralHeader.set(nameBytes, 46);
    centralParts.push(centralHeader);

    offset += localHeader.length + dataBytes.length;
  }

  const centralSize = centralParts.reduce((s, p) => s + p.length, 0);
  const eocd = new Uint8Array(22);
  const ev = new DataView(eocd.buffer);
  ev.setUint32(0, 0x06054b50, true);
  ev.setUint16(8, files.length, true);
  ev.setUint16(10, files.length, true);
  ev.setUint32(12, centralSize, true);
  ev.setUint32(16, offset, true);

  const result = new Uint8Array(offset + centralSize + eocd.length);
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

/**
 * Build a polished Excel (.xlsx) workbook with a styled header banner, frozen
 * filterable table headers, alternating zebra rows, number formatting, favorite
 * badges, and clickable `file://` hyperlinks on each photo's File Name and
 * Photo Link (Path) cells.
 */
export function buildCatalogXlsxBytes(
  rows: CatalogExportRow[],
  scopeLabel = "All Photos",
): Uint8Array {
  const headers = [
    "#",
    "File Name",
    "Photo Link (Path)",
    "Folder",
    "Format",
    "Size",
    "Size (Bytes)",
    "Dimensions",
    "Taken",
    "Capture Device",
    "Lens",
    "Editing Software",
    "Metadata Status",
    "Favorite",
    "BLAKE3 Hash",
  ];
  const lastCol = colRef(headers.length - 1, 1).replace(/\d+$/, "");

  const strCell = (c: number, r: number, v: string, s: number) =>
    `<c r="${colRef(c, r)}" t="inlineStr" s="${s}"><is><t>${xmlEscape(v)}</t></is></c>`;
  const numCell = (c: number, r: number, v: number, s: number) =>
    `<c r="${colRef(c, r)}" s="${s}"><v>${v}</v></c>`;

  const totalBytes = rows.reduce((sum, r) => sum + r.sizeBytes, 0);
  const favoriteCount = rows.filter((r) => r.favorite).length;
  const exportedStr = new Date().toLocaleString("en-US", {
    year: "numeric",
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });

  // Style indices (cellXfs):
  // 0: even text (white)         1: odd text (#F8FAFC)
  // 2: title banner (navy)       3: subtitle banner (soft blue)
  // 4: table header (royal blue) 5: even hyperlink (white + blue underline)
  // 6: odd hyperlink (alt + blue)7: even number #,##0
  // 8: odd number #,##0          9: even centered text
  // 10: odd centered text        11: favorite Yes (green pill)
  // 12: favorite No (muted)      13: even index (#)
  // 14: odd index (#)

  const sheetRows: string[] = [
    `<row r="1" ht="30" customHeight="1">${strCell(0, 1, `Photo Discovery — Catalog Report (${scopeLabel})`, 2)}</row>`,
    `<row r="2" ht="20" customHeight="1">${strCell(0, 2, `Generated ${exportedStr}  |  ${rows.length.toLocaleString()} photos  |  ${formatBytes(totalBytes)}  |  ${favoriteCount.toLocaleString()} favorites  |  Click any File Name or Photo Link to open`, 3)}</row>`,
    `<row r="3" ht="8" customHeight="1"/>`,
    `<row r="4" ht="24" customHeight="1">${headers.map((h, i) => strCell(i, 4, h, 4)).join("")}</row>`,
  ];
  const hyperlinks: string[] = [];
  const sheetRels: string[] = [];

  rows.forEach((row, idx) => {
    const r = idx + 5;
    const odd = idx % 2 === 1;
    const textStyle = odd ? 1 : 0;
    const numStyle = odd ? 8 : 7;
    const centerStyle = odd ? 10 : 9;
    const idxStyle = odd ? 14 : 13;
    const dims =
      row.width && row.height ? `${row.width}x${row.height}` : row.extension;
    const fileUrl = pathToFileUrl(row.path);
    const hasLink = fileUrl.length > 0;
    const linkStyle = hasLink ? (odd ? 6 : 5) : textStyle;

    if (hasLink) {
      const relId = `rId${idx + 1}`;
      sheetRels.push(
        `  <Relationship Id="${relId}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="${xmlEscape(fileUrl)}" TargetMode="External"/>`,
      );
      hyperlinks.push(
        `<hyperlink ref="${colRef(1, r)}" r:id="${relId}" tooltip="Open photo"/>`,
      );
      hyperlinks.push(
        `<hyperlink ref="${colRef(2, r)}" r:id="${relId}" tooltip="Open photo"/>`,
      );
    }

    sheetRows.push(
      `<row r="${r}" ht="20" customHeight="1">${[
        numCell(0, r, idx + 1, idxStyle),
        strCell(1, r, row.fileName, linkStyle),
        strCell(2, r, row.path, linkStyle),
        strCell(3, r, row.folderName, textStyle),
        strCell(4, r, row.extension.toUpperCase(), centerStyle),
        strCell(5, r, formatBytes(row.sizeBytes), centerStyle),
        numCell(6, r, row.sizeBytes, numStyle),
        strCell(7, r, dims, centerStyle),
        strCell(8, r, formatIso(row.takenAt ?? row.modifiedAt), centerStyle),
        strCell(9, r, row.camera ?? "", textStyle),
        strCell(10, r, row.lens ?? "", textStyle),
        strCell(11, r, row.editingSoftware ?? "", textStyle),
        strCell(12, r, row.metadataStatus, centerStyle),
        strCell(13, r, row.favorite ? "Yes" : "No", row.favorite ? 11 : 12),
        strCell(14, r, row.contentHash ?? "", textStyle),
      ].join("")}</row>`,
    );
  });

  const lastRow = Math.max(4, rows.length + 4);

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
  <sheets><sheet name="Catalog Report" sheetId="1" r:id="rId1"/></sheets>
</workbook>`;
  const workbookRels = `<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>`;
  const styles = `<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <fonts count="7">
    <font><sz val="10"/><color rgb="FF0F172A"/><name val="Segoe UI"/></font>
    <font><b/><sz val="14"/><color rgb="FFFFFFFF"/><name val="Segoe UI"/></font>
    <font><sz val="9.5"/><color rgb="FF334155"/><name val="Segoe UI"/></font>
    <font><b/><sz val="10"/><color rgb="FFFFFFFF"/><name val="Segoe UI"/></font>
    <font><u/><sz val="10"/><color rgb="FF1D4ED8"/><name val="Segoe UI"/></font>
    <font><b/><sz val="10"/><color rgb="FF15803D"/><name val="Segoe UI"/></font>
    <font><sz val="10"/><color rgb="FF94A3B8"/><name val="Segoe UI"/></font>
  </fonts>
  <fills count="7">
    <fill><patternFill patternType="none"/></fill>
    <fill><patternFill patternType="gray125"/></fill>
    <fill><patternFill patternType="solid"><fgColor rgb="FFF8FAFC"/></patternFill></fill>
    <fill><patternFill patternType="solid"><fgColor rgb="FF0F172A"/></patternFill></fill>
    <fill><patternFill patternType="solid"><fgColor rgb="FFEFF6FF"/></patternFill></fill>
    <fill><patternFill patternType="solid"><fgColor rgb="FF1E3A8A"/></patternFill></fill>
    <fill><patternFill patternType="solid"><fgColor rgb="FFDCFCE7"/></patternFill></fill>
  </fills>
  <borders count="3">
    <border><left/><right/><top/><bottom/><diagonal/></border>
    <border><left/><right/><top/><bottom style="thin"><color rgb="FFE2E8F0"/></bottom><diagonal/></border>
    <border><left/><right/><top/><bottom style="medium"><color rgb="FF2563EB"/></bottom><diagonal/></border>
  </borders>
  <cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>
  <cellXfs count="15">
    <xf numFmtId="0" fontId="0" fillId="0" borderId="1" xfId="0" applyFont="1" applyBorder="1" applyAlignment="1"><alignment vertical="center"/></xf>
    <xf numFmtId="0" fontId="0" fillId="2" borderId="1" xfId="0" applyFont="1" applyFill="1" applyBorder="1" applyAlignment="1"><alignment vertical="center"/></xf>
    <xf numFmtId="0" fontId="1" fillId="3" borderId="2" xfId="0" applyFont="1" applyFill="1" applyBorder="1" applyAlignment="1"><alignment vertical="center" indent="1"/></xf>
    <xf numFmtId="0" fontId="2" fillId="4" borderId="1" xfId="0" applyFont="1" applyFill="1" applyBorder="1" applyAlignment="1"><alignment vertical="center" indent="1"/></xf>
    <xf numFmtId="0" fontId="3" fillId="5" borderId="1" xfId="0" applyFont="1" applyFill="1" applyBorder="1" applyAlignment="1"><alignment vertical="center"/></xf>
    <xf numFmtId="0" fontId="4" fillId="0" borderId="1" xfId="0" applyFont="1" applyBorder="1" applyAlignment="1"><alignment vertical="center"/></xf>
    <xf numFmtId="0" fontId="4" fillId="2" borderId="1" xfId="0" applyFont="1" applyFill="1" applyBorder="1" applyAlignment="1"><alignment vertical="center"/></xf>
    <xf numFmtId="3" fontId="0" fillId="0" borderId="1" xfId="0" applyNumberFormat="1" applyFont="1" applyBorder="1" applyAlignment="1"><alignment horizontal="right" vertical="center"/></xf>
    <xf numFmtId="3" fontId="0" fillId="2" borderId="1" xfId="0" applyNumberFormat="1" applyFont="1" applyFill="1" applyBorder="1" applyAlignment="1"><alignment horizontal="right" vertical="center"/></xf>
    <xf numFmtId="0" fontId="0" fillId="0" borderId="1" xfId="0" applyFont="1" applyBorder="1" applyAlignment="1"><alignment horizontal="center" vertical="center"/></xf>
    <xf numFmtId="0" fontId="0" fillId="2" borderId="1" xfId="0" applyFont="1" applyFill="1" applyBorder="1" applyAlignment="1"><alignment horizontal="center" vertical="center"/></xf>
    <xf numFmtId="0" fontId="5" fillId="6" borderId="1" xfId="0" applyFont="1" applyFill="1" applyBorder="1" applyAlignment="1"><alignment horizontal="center" vertical="center"/></xf>
    <xf numFmtId="0" fontId="6" fillId="0" borderId="1" xfId="0" applyFont="1" applyBorder="1" applyAlignment="1"><alignment horizontal="center" vertical="center"/></xf>
    <xf numFmtId="0" fontId="6" fillId="0" borderId="1" xfId="0" applyFont="1" applyBorder="1" applyAlignment="1"><alignment horizontal="center" vertical="center"/></xf>
    <xf numFmtId="0" fontId="6" fillId="2" borderId="1" xfId="0" applyFont="1" applyFill="1" applyBorder="1" applyAlignment="1"><alignment horizontal="center" vertical="center"/></xf>
  </cellXfs>
</styleSheet>`;
  const colsXml = `<cols>
    <col min="1" max="1" width="7" customWidth="1"/>
    <col min="2" max="2" width="28" customWidth="1"/>
    <col min="3" max="3" width="60" customWidth="1"/>
    <col min="4" max="4" width="20" customWidth="1"/>
    <col min="5" max="5" width="10" customWidth="1"/>
    <col min="6" max="6" width="12" customWidth="1"/>
    <col min="7" max="7" width="15" customWidth="1"/>
    <col min="8" max="8" width="14" customWidth="1"/>
    <col min="9" max="9" width="20" customWidth="1"/>
    <col min="10" max="10" width="24" customWidth="1"/>
    <col min="11" max="11" width="24" customWidth="1"/>
    <col min="12" max="12" width="24" customWidth="1"/>
    <col min="13" max="13" width="16" customWidth="1"/>
    <col min="14" max="14" width="11" customWidth="1"/>
    <col min="15" max="15" width="36" customWidth="1"/>
  </cols>`;
  const mergeCellsXml = `<mergeCells count="2"><mergeCell ref="A1:${lastCol}1"/><mergeCell ref="A2:${lastCol}2"/></mergeCells>`;
  const autoFilterXml = `<autoFilter ref="A4:${lastCol}${lastRow}"/>`;
  const hyperlinksXml =
    hyperlinks.length > 0 ? `<hyperlinks>${hyperlinks.join("")}</hyperlinks>` : "";
  const sheet1 = `<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheetViews><sheetView tabSelected="1" workbookViewId="0"><pane ySplit="4" topLeftCell="A5" activePane="bottomLeft" state="frozen"/></sheetView></sheetViews>
  ${colsXml}
  <sheetData>${sheetRows.join("")}</sheetData>
  ${autoFilterXml}
  ${mergeCellsXml}
  ${hyperlinksXml}
</worksheet>`;

  const files: { name: string; content: string }[] = [
    { name: "[Content_Types].xml", content: contentTypes },
    { name: "_rels/.rels", content: rootRels },
    { name: "xl/workbook.xml", content: workbook },
    { name: "xl/_rels/workbook.xml.rels", content: workbookRels },
    { name: "xl/styles.xml", content: styles },
    { name: "xl/worksheets/sheet1.xml", content: sheet1 },
  ];

  if (sheetRels.length > 0) {
    const sheet1Rels = `<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
${sheetRels.join("\n")}
</Relationships>`;
    files.push({
      name: "xl/worksheets/_rels/sheet1.xml.rels",
      content: sheet1Rels,
    });
  }

  return buildZipStore(files);
}

/* -------------------------------------------------------------------------- */
/* PDF 1.4 Catalog Report Generator (with clickable file:// photo links)      */
/* -------------------------------------------------------------------------- */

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

function pdfUriEscape(uri: string): string {
  return uri
    .replace(/\\/g, "\\\\")
    .replace(/\(/g, "\\(")
    .replace(/\)/g, "\\)");
}

function estimateHelveticaWidth(text: string, size: number, bold = false): number {
  const clean = sanitizePdfText(text);
  let units = 0;
  for (let i = 0; i < clean.length; i += 1) {
    const ch = clean[i];
    if ("ilI1.,:;!'| ".includes(ch)) {
      units += 0.28;
    } else if ("tfrj()[]/\\-".includes(ch)) {
      units += 0.35;
    } else if ("WMmw@%".includes(ch)) {
      units += 0.82;
    } else if (ch >= "A" && ch <= "Z") {
      units += 0.67;
    } else {
      units += 0.54;
    }
  }
  return units * size * (bold ? 1.05 : 1);
}

function truncateTextToWidth(
  text: string,
  maxWidth: number,
  size: number,
  bold = false,
): string {
  const clean = sanitizePdfText(text);
  if (estimateHelveticaWidth(clean, size, bold) <= maxWidth) return clean;
  const ellipsis = "...";
  const ellipsisW = estimateHelveticaWidth(ellipsis, size, bold);
  let end = clean.length;
  while (
    end > 1 &&
    estimateHelveticaWidth(clean.slice(0, end), size, bold) + ellipsisW > maxWidth
  ) {
    end -= 1;
  }
  return `${clean.slice(0, end)}${ellipsis}`;
}

function wrapPathToWidth(path: string, maxWidth: number, size: number): string[] {
  const clean = sanitizePdfText(path);
  if (estimateHelveticaWidth(clean, size, false) <= maxWidth) {
    return [clean];
  }
  const lines: string[] = [];
  let remaining = clean;

  while (remaining.length > 0) {
    if (estimateHelveticaWidth(remaining, size, false) <= maxWidth) {
      lines.push(remaining);
      break;
    }
    // Find the farthest character index that fits in maxWidth
    let fit = 1;
    while (
      fit < remaining.length &&
      estimateHelveticaWidth(remaining.slice(0, fit + 1), size, false) <= maxWidth
    ) {
      fit += 1;
    }
    // Prefer breaking at a path separator or word boundary
    let breakAt = -1;
    for (let i = fit; i > Math.max(12, Math.floor(fit * 0.45)); i -= 1) {
      const ch = remaining[i - 1];
      if (ch === "\\" || ch === "/" || ch === " " || ch === "-") {
        breakAt = i;
        break;
      }
    }
    const cut = breakAt > 0 ? breakAt : fit;
    lines.push(remaining.slice(0, cut).trimEnd());
    remaining = remaining.slice(cut).trimStart();
  }

  return lines.length > 0 ? lines : [clean];
}

interface PdfTextOp {
  font: "F1" | "F2";
  size: number;
  x: number;
  y: number;
  color: [number, number, number];
  text: string;
}

interface PdfRectOp {
  x: number;
  y: number;
  w: number;
  h: number;
  fill?: [number, number, number];
  stroke?: [number, number, number];
  strokeWidth?: number;
}

interface PdfLineOp {
  x1: number;
  y1: number;
  x2: number;
  y2: number;
  color: [number, number, number];
  width?: number;
}

interface PdfLinkAnnot {
  x1: number;
  y1: number;
  x2: number;
  y2: number;
  uri: string;
}

type PdfDrawOp =
  | { kind: "text"; op: PdfTextOp }
  | { kind: "rect"; op: PdfRectOp }
  | { kind: "line"; op: PdfLineOp };

interface PdfPageData {
  ops: PdfDrawOp[];
  links: PdfLinkAnnot[];
}

const PDF_PAGE_W = 595.28; // A4 portrait width (pt)
const PDF_PAGE_H = 841.89; // A4 portrait height (pt)
const PDF_MARGIN_X = 36;
const PDF_CONTENT_W = PDF_PAGE_W - PDF_MARGIN_X * 2;
const PDF_TOP_Y = PDF_PAGE_H - 36;
const PDF_BOTTOM_Y = 46;

const COLOR_NAVY: [number, number, number] = [0.06, 0.09, 0.16];
const COLOR_SLATE: [number, number, number] = [0.28, 0.34, 0.43];
const COLOR_MUTED: [number, number, number] = [0.45, 0.51, 0.6];
const COLOR_BORDER: [number, number, number] = [0.87, 0.9, 0.94];
const COLOR_SURFACE_ALT: [number, number, number] = [0.975, 0.982, 0.992];
const COLOR_BLUE: [number, number, number] = [0.15, 0.39, 0.92];
const COLOR_BLUE_DARK: [number, number, number] = [0.11, 0.31, 0.85];
const COLOR_BLUE_SOFT: [number, number, number] = [0.93, 0.96, 1.0];
const COLOR_BLUE_BORDER: [number, number, number] = [0.75, 0.86, 0.99];
const COLOR_GREEN: [number, number, number] = [0.08, 0.5, 0.24];
const COLOR_GREEN_SOFT: [number, number, number] = [0.91, 0.98, 0.93];
const COLOR_AMBER: [number, number, number] = [0.85, 0.47, 0.03];
const COLOR_INDIGO: [number, number, number] = [0.31, 0.27, 0.9];

/**
 * Generate a polished, multi-page PDF 1.4 catalog report with clickable
 * `file://` URI link annotations for every photo.
 */
export function buildCatalogPdfBytes(
  rows: CatalogExportRow[],
  scopeLabel: string,
): Uint8Array {
  const pages: PdfPageData[] = [];
  let currentPage: PdfPageData = { ops: [], links: [] };
  let cursorY = PDF_TOP_Y;

  const addText = (
    text: string,
    x: number,
    y: number,
    size: number,
    font: "F1" | "F2" = "F1",
    color: [number, number, number] = COLOR_NAVY,
  ) => {
    currentPage.ops.push({ kind: "text", op: { font, size, x, y, color, text } });
  };

  const addRect = (
    x: number,
    y: number,
    w: number,
    h: number,
    fill?: [number, number, number],
    stroke?: [number, number, number],
    strokeWidth = 0.6,
  ) => {
    currentPage.ops.push({
      kind: "rect",
      op: { x, y, w, h, fill, stroke, strokeWidth },
    });
  };

  const addLine = (
    x1: number,
    y1: number,
    x2: number,
    y2: number,
    color: [number, number, number] = COLOR_BORDER,
    width = 0.6,
  ) => {
    currentPage.ops.push({ kind: "line", op: { x1, y1, x2, y2, color, width } });
  };

  const addLinkArea = (
    x1: number,
    y1: number,
    x2: number,
    y2: number,
    uri: string,
  ) => {
    if (!uri) return;
    currentPage.links.push({ x1, y1, x2, y2, uri });
  };

  const startContinuationPage = () => {
    if (currentPage.ops.length > 0) {
      pages.push(currentPage);
    }
    currentPage = { ops: [], links: [] };
    cursorY = PDF_TOP_Y;

    // Compact running header on pages 2..N
    addText("Photo Discovery - Catalog Report", PDF_MARGIN_X, cursorY - 10, 9, "F2", COLOR_NAVY);
    const scopeNote = `Scope: ${truncateTextToWidth(scopeLabel, 180, 8.2)}`;
    const scopeW = estimateHelveticaWidth(scopeNote, 8.2);
    addText(
      scopeNote,
      PDF_PAGE_W - PDF_MARGIN_X - scopeW,
      cursorY - 10,
      8.2,
      "F1",
      COLOR_MUTED,
    );
    addLine(PDF_MARGIN_X, cursorY - 17, PDF_PAGE_W - PDF_MARGIN_X, cursorY - 17, COLOR_BORDER, 0.75);
    cursorY -= 30;
  };

  const ensureSpace = (neededHeight: number) => {
    if (cursorY - neededHeight < PDF_BOTTOM_Y) {
      startContinuationPage();
    }
  };

  const exportedStr = new Date().toLocaleString("en-US", {
    year: "numeric",
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
  const totalBytes = rows.reduce((sum, r) => sum + r.sizeBytes, 0);
  const favoriteCount = rows.filter((r) => r.favorite).length;

  // --- Page 1 Hero Header Banner ---
  const bannerH = 66;
  const bannerBottom = cursorY - bannerH;
  addRect(PDF_MARGIN_X, bannerBottom, PDF_CONTENT_W, bannerH, COLOR_NAVY);
  addRect(PDF_MARGIN_X, bannerBottom, PDF_CONTENT_W, 3, COLOR_BLUE);

  addText("PHOTO DISCOVERY", PDF_MARGIN_X + 16, cursorY - 18, 7.5, "F2", [0.58, 0.77, 0.99]);
  addText("Catalog Report", PDF_MARGIN_X + 16, cursorY - 37, 17.5, "F2", [1, 1, 1]);
  addText(
    `Generated ${exportedStr}  |  Scope: ${truncateTextToWidth(scopeLabel, 210, 8.5)}`,
    PDF_MARGIN_X + 16,
    cursorY - 53,
    8.5,
    "F1",
    [0.78, 0.84, 0.91],
  );

  const hintText = "Click any photo or Open button";
  const hintW = estimateHelveticaWidth(hintText, 7.8) + 16;
  const hintX = PDF_MARGIN_X + PDF_CONTENT_W - hintW - 14;
  addRect(hintX, cursorY - 40, hintW, 18, [0.13, 0.18, 0.28], [0.24, 0.32, 0.46], 0.6);
  addText(hintText, hintX + 8, cursorY - 34, 7.8, "F1", [0.85, 0.91, 0.98]);

  cursorY = bannerBottom - 14;

  // --- 4 KPI Summary Cards ---
  const kpiGap = 8;
  const kpiW = (PDF_CONTENT_W - kpiGap * 3) / 4;
  const kpiH = 46;
  const kpis: { label: string; value: string; accent: [number, number, number] }[] = [
    { label: "PHOTOS EXPORTED", value: rows.length.toLocaleString(), accent: COLOR_BLUE },
    { label: "COMBINED SIZE", value: formatBytes(totalBytes), accent: COLOR_INDIGO },
    { label: "FAVORITES", value: favoriteCount.toLocaleString(), accent: COLOR_AMBER },
    { label: "SCOPE", value: truncateTextToWidth(scopeLabel, kpiW - 18, 10.5, true), accent: COLOR_GREEN },
  ];

  kpis.forEach((kpi, i) => {
    const kx = PDF_MARGIN_X + i * (kpiW + kpiGap);
    const ky = cursorY - kpiH;
    addRect(kx, ky, kpiW, kpiH, [1, 1, 1], COLOR_BORDER, 0.7);
    addRect(kx, cursorY - 2.5, kpiW, 2.5, kpi.accent);
    addText(kpi.label, kx + 10, cursorY - 16, 7, "F2", COLOR_MUTED);
    addText(kpi.value, kx + 10, cursorY - 34, 11.5, "F2", COLOR_NAVY);
  });

  cursorY -= kpiH + 18;

  // --- Section Header ---
  addText("PHOTO ENTRIES", PDF_MARGIN_X, cursorY, 8.5, "F2", COLOR_SLATE);
  const countLabel = `${rows.length.toLocaleString()} item${rows.length === 1 ? "" : "s"}`;
  addText(
    countLabel,
    PDF_PAGE_W - PDF_MARGIN_X - estimateHelveticaWidth(countLabel, 8.2),
    cursorY,
    8.2,
    "F1",
    COLOR_MUTED,
  );
  addLine(PDF_MARGIN_X, cursorY - 6, PDF_PAGE_W - PDF_MARGIN_X, cursorY - 6, COLOR_BORDER, 0.8);
  cursorY -= 14;

  // --- Photo Entry Cards ---
  const openBtnLabel = "Open Photo";
  const openBtnW = 58;
  const openBtnH = 16;

  rows.forEach((row, idx) => {
    const fileUrl = pathToFileUrl(row.path);
    const pathMaxW = PDF_CONTENT_W - 24;
    const pathLines = wrapPathToWidth(row.path, pathMaxW, 7.5);

    const metaParts: string[] = [];
    if (row.width && row.height) {
      metaParts.push(`${row.width}x${row.height}`);
    } else if (row.extension) {
      metaParts.push(row.extension.toUpperCase());
    }
    metaParts.push(formatBytes(row.sizeBytes));
    const dateStr = formatIso(row.takenAt ?? row.modifiedAt);
    if (dateStr) metaParts.push(dateStr);
    if (row.camera) metaParts.push(row.camera);
    if (row.editingSoftware) metaParts.push(row.editingSoftware);
    const metaLine = truncateTextToWidth(metaParts.join("  |  "), PDF_CONTENT_W - 24, 7.9);

    const cardH = 38 + pathLines.length * 10 + 6;
    ensureSpace(cardH + 6);

    const cardBottom = cursorY - cardH;
    const cardBg: [number, number, number] = idx % 2 === 1 ? COLOR_SURFACE_ALT : [1, 1, 1];
    addRect(PDF_MARGIN_X, cardBottom, PDF_CONTENT_W, cardH, cardBg, COLOR_BORDER, 0.55);

    // Subtle left accent stripe for favorites
    if (row.favorite) {
      addRect(PDF_MARGIN_X, cardBottom, 3, cardH, COLOR_AMBER);
    }

    // Row 1: Index pill + File Name + Favorite tag + Open Photo button
    const row1Y = cursorY - 15;
    const idxText = `#${idx + 1}`;
    const idxPillW = Math.max(22, estimateHelveticaWidth(idxText, 7.2, true) + 10);
    addRect(PDF_MARGIN_X + 10, row1Y - 3, idxPillW, 13, [0.93, 0.95, 0.97]);
    addText(idxText, PDF_MARGIN_X + 15, row1Y + 0.5, 7.2, "F2", COLOR_SLATE);

    const titleX = PDF_MARGIN_X + 10 + idxPillW + 8;
    const favTagW = row.favorite ? 46 : 0;
    const titleMaxW = PDF_CONTENT_W - (titleX - PDF_MARGIN_X) - openBtnW - favTagW - 22;
    const titleDisplay = truncateTextToWidth(row.fileName, titleMaxW, 9.6, true);
    const titleW = estimateHelveticaWidth(titleDisplay, 9.6, true);
    addText(titleDisplay, titleX, row1Y, 9.6, "F2", COLOR_NAVY);
    addLinkArea(titleX, row1Y - 2, titleX + titleW, row1Y + 10, fileUrl);

    if (row.favorite) {
      const favX = titleX + titleW + 8;
      addRect(favX, row1Y - 2.5, 42, 12.5, COLOR_GREEN_SOFT);
      addText("FAVORITE", favX + 5, row1Y + 1, 6.5, "F2", COLOR_GREEN);
    }

    // Right-aligned Open Photo pill button
    const btnX = PDF_MARGIN_X + PDF_CONTENT_W - openBtnW - 10;
    const btnY = row1Y - 4;
    addRect(btnX, btnY, openBtnW, openBtnH, COLOR_BLUE_SOFT, COLOR_BLUE_BORDER, 0.65);
    const btnTextW = estimateHelveticaWidth(openBtnLabel, 7.4, true);
    addText(
      openBtnLabel,
      btnX + (openBtnW - btnTextW) / 2,
      btnY + 5,
      7.4,
      "F2",
      COLOR_BLUE_DARK,
    );
    addLinkArea(btnX, btnY, btnX + openBtnW, btnY + openBtnH, fileUrl);

    // Row 2: Metadata line
    const row2Y = cursorY - 28;
    addText(metaLine, PDF_MARGIN_X + 10, row2Y, 7.9, "F1", COLOR_SLATE);

    // Row 3+: Clickable file path (clean, exact-width hitbox, no oversized underline)
    let pathY = cursorY - 40;
    for (const pl of pathLines) {
      const plW = Math.min(pathMaxW, estimateHelveticaWidth(pl, 7.5));
      addText(pl, PDF_MARGIN_X + 10, pathY, 7.5, "F1", COLOR_BLUE_DARK);
      addLinkArea(PDF_MARGIN_X + 10, pathY - 1.5, PDF_MARGIN_X + 10 + plW, pathY + 8.5, fileUrl);
      pathY -= 10;
    }

    cursorY = cardBottom - 6;
  });

  if (currentPage.ops.length > 0 || pages.length === 0) {
    pages.push(currentPage);
  }

  // Page footers
  const totalPages = pages.length;
  pages.forEach((page, idx) => {
    page.ops.push({
      kind: "line",
      op: {
        x1: PDF_MARGIN_X,
        y1: 32,
        x2: PDF_PAGE_W - PDF_MARGIN_X,
        y2: 32,
        color: COLOR_BORDER,
        width: 0.6,
      },
    });
    page.ops.push({
      kind: "text",
      op: {
        font: "F1",
        size: 7.8,
        x: PDF_MARGIN_X,
        y: 20,
        color: COLOR_MUTED,
        text: "Photo Discovery  |  Read-Only Local Catalog Report",
      },
    });
    const pageStr = `Page ${idx + 1} of ${totalPages}`;
    const pageW = estimateHelveticaWidth(pageStr, 7.8);
    page.ops.push({
      kind: "text",
      op: {
        font: "F1",
        size: 7.8,
        x: PDF_PAGE_W - PDF_MARGIN_X - pageW,
        y: 20,
        color: COLOR_MUTED,
        text: pageStr,
      },
    });
  });

  // Build PDF 1.4 objects with dynamic IDs so per-page Link annotations fit cleanly
  // 1: Catalog, 2: Pages, 3: Helvetica, 4: Helvetica-Bold
  const objects: string[] = [
    "", // placeholder 1
    "", // placeholder 2
    "3 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>\nendobj\n",
    "4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>\nendobj\n",
  ];
  const pageObjIds: number[] = [];

  for (const page of pages) {
    const streamLines: string[] = [];
    for (const item of page.ops) {
      if (item.kind === "rect") {
        const { x, y, w, h, fill, stroke, strokeWidth = 0.6 } = item.op;
        streamLines.push("q");
        if (fill) {
          streamLines.push(
            `${fill[0].toFixed(3)} ${fill[1].toFixed(3)} ${fill[2].toFixed(3)} rg`,
          );
        }
        if (stroke) {
          streamLines.push(
            `${stroke[0].toFixed(3)} ${stroke[1].toFixed(3)} ${stroke[2].toFixed(3)} RG ${strokeWidth.toFixed(2)} w`,
          );
        }
        streamLines.push(
          `${x.toFixed(2)} ${y.toFixed(2)} ${w.toFixed(2)} ${h.toFixed(2)} re`,
        );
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
    const contentId = objects.length + 1;
    objects.push(
      `${contentId} 0 obj\n<< /Length ${streamBody.length} >>\nstream\n${streamBody}\nendstream\nendobj\n`,
    );

    const annotIds: number[] = [];
    for (const link of page.links) {
      const annotId = objects.length + 1;
      annotIds.push(annotId);
      objects.push(
        `${annotId} 0 obj\n<< /Type /Annot /Subtype /Link /Rect [${link.x1.toFixed(2)} ${link.y1.toFixed(2)} ${link.x2.toFixed(2)} ${link.y2.toFixed(2)}] /Border [0 0 0] /A << /S /URI /URI (${pdfUriEscape(link.uri)}) >> >>\nendobj\n`,
      );
    }

    const pageId = objects.length + 1;
    pageObjIds.push(pageId);
    const annotsEntry =
      annotIds.length > 0
        ? ` /Annots [${annotIds.map((id) => `${id} 0 R`).join(" ")}]`
        : "";
    objects.push(
      `${pageId} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 ${PDF_PAGE_W.toFixed(2)} ${PDF_PAGE_H.toFixed(2)}] /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> /Contents ${contentId} 0 R${annotsEntry} >>\nendobj\n`,
    );
  }

  objects[0] = "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n";
  objects[1] = `2 0 obj\n<< /Type /Pages /Kids [${pageObjIds.map((id) => `${id} 0 R`).join(" ")}] /Count ${pages.length} >>\nendobj\n`;

  const encoder = new TextEncoder();
  const chunks: Uint8Array[] = [];
  const headerBytes = encoder.encode("%PDF-1.4\n");
  chunks.push(headerBytes);
  let byteOffset = headerBytes.length;

  const offsets: number[] = [0];
  for (const obj of objects) {
    offsets.push(byteOffset);
    const objBytes = encoder.encode(obj);
    chunks.push(objBytes);
    byteOffset += objBytes.length;
  }

  const xrefOffset = byteOffset;
  let trailer = `xref\n0 ${objects.length + 1}\n`;
  trailer += "0000000000 65535 f \n";
  for (let i = 1; i < offsets.length; i += 1) {
    trailer += `${String(offsets[i]).padStart(10, "0")} 00000 n \n`;
  }
  trailer += `trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${xrefOffset}\n%%EOF\n`;
  chunks.push(encoder.encode(trailer));

  const totalLen = chunks.reduce((s, c) => s + c.length, 0);
  const result = new Uint8Array(totalLen);
  let pos = 0;
  for (const c of chunks) {
    result.set(c, pos);
    pos += c.length;
  }
  return result;
}
