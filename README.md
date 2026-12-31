# Photo Discovery (`picturescan`)

A fast, local-first desktop photo discovery, cataloging, metadata intelligence, and duplicate management application built with **Tauri v2**, **React 19**, **TypeScript**, and **Rust**.

Photo Discovery indexes local folders and drives into a local SQLite catalog without ever modifying your original photo files during scanning or inspection.

---

## Table of Contents

1. [Key Features](#key-features)
2. [Supported Formats](#supported-formats)
3. [Tech Stack & System Architecture](#tech-stack--system-architecture)
4. [Project Structure](#project-structure)
5. [Database Schema & Migrations](#database-schema--migrations)
6. [Core Backend Engines](#core-backend-engines)
7. [Tauri IPC Surface](#tauri-ipc-surface)
8. [Safety, Security & Privacy Invariants](#safety-security--privacy-invariants)
9. [Prerequisites & Getting Started](#prerequisites--getting-started)
10. [Testing, Benchmarks & Manual E2E Checklist](#testing-benchmarks--manual-e2e-checklist)
11. [Keyboard Shortcuts](#keyboard-shortcuts)

---

## Key Features

- **Overview Dashboard**: Real-time library KPIs, storage & format breakdown, device profile, quick scan launcher, and recent activity.
- **Photo Library**: High-speed paginated & keyset-scrolled photo grid with SQLite **FTS5** full-text search, format/favorite/duplicate/date/metadata filters, metadata inspector with on-demand re-extraction, full-screen Lightbox viewer, favorites, and bulk file actions (rename, copy, move, remove from catalog, send to Recycle Bin, Reveal in Explorer).
- **Timeline**: Chronological Year/Month browsing with multi-select filtering, **On This Day** memories, and deep-linking into Photo Library.
- **Duplicates**: Exact-duplicate detection via **BLAKE3** content hashing, reclaimable storage breakdown by root, side-by-side comparison, safe Recycle Bin / catalog removal (automatically prevents deleting the last remaining copy), and exportable duplicate reports.
- **Metadata Insights**: Camera and lens rankings, editing workflow breakdown (Original vs. Edited + top editing software), native HDR classification, metadata health diagnostics, and one-click filtering into Photo Library.
- **Folders & Drives**: Local drive discovery, scan root management (add, rename, toggle, relocate, remove), nested folder tree browsing, and per-root Quick or Deep scans.
- **Live Sync & Background Scanning**:
  - 4 scan modes: `Initial`, `Incremental`, `Quick`, and `Deep` (full hash + metadata verification).
  - Pause, resume, and cancel controls with live progress and event logs via the Scan Popup.
  - 3-layer automatic sync (`notify` real-time filesystem watcher with debouncing, periodic verification, and non-blocking startup recovery).
  - Native OS drag-and-drop import for folders and individual image files.
- **Activity & Scan History**: Live activity feed, filterable event log, and historical scan session metrics.
- **Reports & Exports**: Zero-dependency export engine supporting **PDF**, **Excel (`.xlsx`)**, **HTML**, **CSV**, **JSON**, and **TXT** via the native save dialog.
- **Settings**: Light/Dark/System theme, startup view, device display name, custom folder exclusions (persisted in SQLite), thumbnail cache clearing, and SQLite `VACUUM` maintenance.

---

## Supported Formats

| Category | Extensions |
|---|---|
| **Standard Raster** | `JPG`, `JPEG`, `PNG`, `WEBP`, `BMP`, `GIF`, `TIFF`, `TIF` |
| **Apple / High Efficiency** | `HEIC`, `HEIF` |
| **Camera RAW** | `ARW`, `CR2`, `CR3`, `NEF`, `NRW`, `RAF`, `DNG`, `SRF`, `SR2`, `ORF`, `RW2`, `PEF` |

> HEIC/HEIF and RAW formats are decoded/transcoded on demand for fast web previews and thumbnails (using embedded JPEG previews and Windows Imaging Component where available).

---

## Tech Stack & System Architecture

| Layer | Technology | Purpose |
|---|---|---|
| **Desktop Shell** | Tauri v2 (`tauri`, `tauri-plugin-dialog`, `tauri-plugin-opener`) | Native windowing, IPC, OS drag-and-drop, file dialogs, and async `picturescan://` custom image protocol. |
| **Frontend** | React 19, TypeScript 6, Vite 8 | Component UI, custom Fluent/Mica CSS design system, typed IPC client (`src/api/tauri.ts`). |
| **Backend Core** | Rust (Edition 2024) | Multi-threaded scanning, indexing, file operations, and 43 Tauri IPC commands. |
| **Database** | SQLite (`rusqlite 0.32`, bundled) | WAL mode, pooled read-only connections, FTS5 full-text search (`photos_fts`), 7 append-only migrations. |
| **Scanner & Hashing** | `walkdir 2`, `blake3 1` | Read-only recursive discovery, symlink/junction loop protection, fast cryptographic duplicate hashing. |
| **Live File Watcher** | `notify 6` | Debounced real-time directory monitoring (`ReadDirectoryChangesW` on Windows). |
| **Image & Thumbnails** | `image 0.25`, `windows 0.62` (WIC) | Priority-limited concurrent decoding, singleflight deduplication, EXIF orientation, 2 GiB LRU disk cache. |
| **Metadata Engine** | `kamadak-exif 0.5` + custom parsers | EXIF/TIFF (with tolerant fallback), XMP, IPTC-IIM, ICC profiles, PNG text chunks, RAW headers, HDR & provenance tracking. |
| **OS Integration** | `windows 0.62` (`Win32_UI_Shell`) | Native Recycle Bin (`SHFileOperationW`) and Explorer file reveal (`SHOpenFolderAndSelectItems`). |
| **Export Builders** | Pure TypeScript (`src/utils/`) | Built-in PDF 1.4, OOXML `.xlsx` (ZIP store), HTML, CSV, JSON, and TXT generators. |
| **Testing** | Vitest 5, Testing Library, `cargo test` | Automated frontend component tests and Rust unit/integration/scalability tests. |

```text
┌────────────────────────────────────────────────────────────────────┐
│                    React 19 + TypeScript Frontend                  │
│  Pages: Overview · Library · Timeline · Duplicates · Insights ·    │
│         Folders · Activity · Settings                              │
│  Utils: PDF 1.4 · OOXML .xlsx · HTML · CSV · JSON · TXT Exports    │
└───────────────┬────────────────────────────────┬───────────────────┘
                │ Tauri IPC (43 commands,        │ Custom URI Protocol
                │ 3 scan events, OS drag-drop)   │ picturescan://thumb|photo/:id
┌───────────────▼────────────────────────────────▼───────────────────┐
│                      Rust Backend (Tauri v2)                       │
│  ┌─────────────┐ ┌──────────────┐ ┌──────────────┐ ┌────────────┐  │
│  │   roots.rs  │ │  scanner.rs  │ │   sync.rs    │ │ library.rs │  │
│  │ Path norm & │ │ walkdir +    │ │ notify 3-lyr │ │ Queries &  │  │
│  │ drive scan  │ │ blake3 scan  │ │ watcher/sync │ │ CRUD ops   │  │
│  └──────┬──────┘ └──────┬───────┘ └──────┬───────┘ └─────┬──────┘  │
│         │               │                │               │         │
│  ┌──────▼───────────────▼────────────────▼───────────────▼──────┐  │
│  │             db.rs — SQLite (WAL, Read Pool, FTS5)            │  │
│  └──────────────────────────────────────────────────────────────┘  │
│  ┌──────────────────────────────┐ ┌─────────────────────────────┐  │
│  │        thumbnails.rs         │ │         metadata.rs         │  │
│  │ image + WIC + RAW preview +  │ │ EXIF/TIFF/XMP/IPTC/ICC/PNG  │  │
│  │ 2 GiB LRU cache + limiter    │ │ + HDR + field provenance    │  │
│  └──────────────────────────────┘ └─────────────────────────────┘  │
└────────────────────────────────────────────────────────────────────┘
```

---

## Project Structure

```text
picturescan/
├── public/                     # Static assets (logo.svg)
├── src/                        # React + TypeScript frontend
│   ├── api/tauri.ts            # Typed Tauri IPC wrappers & event subscriptions
│   ├── components/             # Sidebar, CommandPalette, ScanPopup, ExportReportModal, Icons, ui
│   ├── pages/                  # Overview, PhotoLibrary, Timeline, Duplicates, Insights, Folders, Activity, Settings
│   ├── test/                   # Vitest + React Testing Library test suite
│   ├── utils/                  # PDF, XLSX, HTML, CSV, JSON, TXT export generators
│   ├── App.tsx                 # Top-level shell, preferences, drag-and-drop, scan event orchestration
│   └── types.ts                # Shared TypeScript interfaces
├── src-tauri/                  # Rust backend & Tauri configuration
│   ├── capabilities/           # Tauri v2 window permissions
│   ├── src/
│   │   ├── main.rs             # Desktop binary entry point
│   │   ├── lib.rs              # Tauri bootstrap, custom protocol handler, 43 IPC commands
│   │   ├── db.rs               # SQLite WAL setup, read pool, migrations v1–v7, FTS5
│   │   ├── roots.rs            # Scan root validation, Windows path normalization, folder listing, drives
│   │   ├── scanner.rs          # Read-only scanner engine, ScanCoordinator, pause/resume/cancel
│   │   ├── sync.rs             # 3-layer automatic SyncManager (watcher, periodic, startup recovery)
│   │   ├── thumbnails.rs       # Disk thumbnail cache, WIC/RAW decoding, EXIF orientation, LRU eviction
│   │   ├── metadata.rs         # Deep EXIF/XMP/IPTC/ICC/HDR extraction & provenance engine
│   │   ├── library.rs          # Paginated queries, timeline, duplicates, insights, catalog CRUD
│   │   └── error.rs            # Structured serializable AppError enum
│   ├── Cargo.toml
│   └── tauri.conf.json
├── ROADMAP.md                  # Historical P0–P3 phase audit & original test matrix
└── package.json
```

---

## Database Schema & Migrations

Data is stored locally in `<app_data_dir>/picturescan.db` using bundled `rusqlite 0.32`.

- **PRAGMAs**: `journal_mode = WAL`, `foreign_keys = ON`, `synchronous = NORMAL`, `busy_timeout = 5000`.
- **Concurrency**: Serialized writer (`Mutex<Connection>`) paired with a read pool of up to **6** `SQLITE_OPEN_READ_ONLY` WAL connections (`Db::with_read_conn`) so UI queries and `picturescan://` thumbnail requests never stall on background scans.
- **Safety**: `migrate()` enforces a schema downgrade guard via `PRAGMA user_version`, and `reconcile_interrupted_sessions()` marks stale `'running'` sessions as `'cancelled'` on startup without deleting unvisited photos.

| Version | Changes |
|---|---|
| **v1** | Core tables (`scan_roots`, `folders`, `photos`, `scan_sessions`, `activity_events`, `app_settings`), baseline indexes, and cascading FKs. |
| **v2** | Added `last_seen_session_id` to `folders` and `photos` for safe per-root pruning after completed scans. |
| **v3** | Added `favorite`, `camera`, `lens`, `thumb_path` to `photos` + secondary sort/filter indexes. |
| **v4** | Added sync tracking columns on `scan_roots` (`root_type`, `initial_scan_status`, `last_synced_at`, `last_sync_attempt_at`, `last_sync_error`) and detailed metrics on `scan_sessions`. |
| **v5** | Normalized `photos.extension` to lowercase, added composite sort/hash indexes, and created **FTS5** virtual table `photos_fts` (`file_name`, `path`, `camera`) with sync triggers. |
| **v6** | Added case-normalized unique `path_key` columns and indexes on `folders` and `photos` (deduplicating Windows NTFS casing variants). |
| **v7** | Added `metadata_status`, `editing_software`, and `metadata_json` columns to `photos` for deep metadata intelligence. |

---

## Core Backend Engines

- **Scanner Engine (`src-tauri/src/scanner.rs`)**: Uses `walkdir` with `follow_links(false)` and `is_symlink()` filtering. Supports `Initial`, `Incremental`, `Quick` (including targeted dirty-path scans), and `Deep` (full hash + metadata verification) modes. `ScanCoordinator` enforces single-active-scan mutual exclusion and supports pause/resume (`Condvar`) and cancellation.
- **Live Sync Manager (`src-tauri/src/sync.rs`)**:
  - *Layer A*: Recursive `notify` watcher (`ReadDirectoryChangesW` on Windows) with `1500 ms` debouncing and bounded dirty-path queues (max 64 per root before falling back to a full-root Quick Scan).
  - *Layer B*: Periodic verification every `300 s` to catch missed events, overflows, and reconnected drives.
  - *Layer C*: Non-blocking startup recovery restoring watchers and verifying changes made while closed.
- **Thumbnail & Preview Engine (`src-tauri/src/thumbnails.rs`)**: Async `picturescan://` custom URI protocol (`http://picturescan.localhost` on Windows WebView2) serving `/thumb/:id` and `/photo/:id`. Uses `image 0.25` (EXIF orientation), Windows Imaging Component (scaled decodes & HEIC), and RAW embedded JPEG extraction (32 MiB bounded scan), guarded by a priority `DecodeLimiter` (`Viewport > Prefetch > Background`, max 4 concurrent), `InFlightThumbGate` singleflight coalescing, and a 2 GiB LRU disk cache with background orphan cleanup.
- **Metadata Intelligence Engine (`src-tauri/src/metadata.rs`)**: Read-only bounded (2 MiB) extraction of EXIF/TIFF (including tolerant fallback for Lightroom Classic overlapped ExifIFDs), XMP, IPTC-IIM, ICC profiles, PNG text chunks, RAW headers, and native HDR classification. Strictly separates **Capture Device** from **Editing Software** and preserves field provenance and alternate values.

---

## Tauri IPC Surface

### Events (Backend → Frontend)
- `scan:progress` — Throttled `ScanStatusSnapshot` updates
- `scan:log` — Live `ScanLogEntry` items
- `scan:finished` — Terminal `ScanStatusSnapshot` triggering workspace refresh

### Registered Commands (43 Total)

| Domain | Commands |
|---|---|
| **Stats & Activity (3)** | `get_library_stats`, `list_activity_events`, `list_scan_sessions` |
| **Dialogs & Drives (3)** | `pick_folder`, `save_export_file`, `list_local_drives` |
| **Scan Roots & Folders (8)** | `list_scan_roots`, `list_folders`, `add_scan_root`, `import_dropped_paths`, `relocate_scan_root`, `toggle_scan_root`, `update_scan_root_label`, `remove_scan_root` |
| **Settings & Maintenance (5)** | `get_app_settings`, `set_app_setting`, `set_custom_exclusions`, `clear_thumbnail_cache`, `vacuum_database` |
| **Scanner Control (6)** | `queue_scan_roots`, `start_scan`, `pause_scan`, `resume_scan`, `cancel_scan`, `get_scan_status` |
| **Library, Timeline, Insights, Duplicates (9)** | `list_photos`, `list_duplicate_groups`, `get_metadata_insights`, `get_timeline_buckets`, `list_catalog_export_rows`, `get_library_filter_counts`, `toggle_favorite`, `bulk_set_favorite`, `get_format_breakdown` |
| **Metadata Inspection (2)** | `get_photo_metadata`, `reextract_photo_metadata` |
| **File & Shell Actions (7)** | `reveal_in_explorer`, `move_duplicate_to_recycle_bin`, `rename_photo`, `copy_photos_to_folder`, `move_photos_to_folder`, `recycle_photos`, `delete_all_matching_photos` |

---

## Safety, Security & Privacy Invariants

- **100% Local**: No cloud uploads, telemetry, or external network requests. All catalog data and thumbnails stay in the local app data directory.
- **Read-Only Discovery**: Scanning, hashing, thumbnail generation, and metadata extraction open original files strictly read-only.
- **Crash & Cancel Safe**: Interrupting or cancelling a scan never prunes unvisited photos; pruning only occurs per root after a clean full traversal.
- **Loop & Boundary Protection**: Symlinks and Windows directory junctions are never followed (`follow_links(false)`). `validate_reveal_path()` canonicalizes and restricts Explorer reveal and file operations to indexed photos or registered scan roots.
- **Safe Duplicate Removal**: Deleting duplicates moves files to the Windows Recycle Bin (or removes them from the app catalog only) and refuses to delete the last remaining copy in a duplicate group.
- **Strict CSP**: Configured in `src-tauri/tauri.conf.json` limiting scripts to `'self'` and images to `'self'`, `data:`, `blob:`, `http://picturescan.localhost`, and `picturescan://localhost`.

---

## Prerequisites & Getting Started

### Prerequisites
- **Node.js** (v20+ recommended) and npm
- **Rust** toolchain (`rustup`, `cargo`, `rustc` supporting Edition 2024)
- **Supported Platforms**:
  - **Windows 10/11**: WebView2, Windows Imaging Component (WIC) for HEIC/scaled decodes, and native Recycle Bin (`SHFileOperationW`).
  - **macOS (12+)**: Xcode Command Line Tools (`xcode-select --install`), native Finder reveal (`open -R`), macOS Trash (`trash` crate), `/Volumes` drive discovery, and built-in `sips` HEIC/RAW decoding.
  - **Linux (Ubuntu/Debian/Fedora/Arch)**: Tauri v2 WebKitGTK dependencies, FreeDesktop.org Trash (`trash` crate), `xdg-open` reveal, and `/media` / `/run/media` / `/mnt` volume discovery.
    ```bash
    # Ubuntu / Debian dependencies for Tauri v2
    sudo apt-get update && sudo apt-get install -y \
      libwebkit2gtk-4.1-dev build-essential curl wget file \
      libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev patchelf
    ```

### Commands
1. **Install frontend dependencies**
   ```bash
   npm install
   ```
2. **Run in desktop development mode**
   ```bash
   npm run tauri dev
   ```
3. **Build production installer**
   ```bash
   npm run tauri build
   ```

---

## Testing, Benchmarks & Manual E2E Checklist

### Automated Verification

| Check | Command | Latest Verified Result |
|---|---|---|
| **TypeScript type-check** | `npm run lint` | **Pass** — 0 errors |
| **Frontend production bundle** | `npm run build` | **Pass** |
| **Frontend unit/UI tests (Vitest)** | `npm test` | **Pass** — 10 files, **30 passed**, 0 failed |
| **Rust unit & integration tests** | `cargo test --manifest-path src-tauri/Cargo.toml` | **Pass** — **108 passed**, 0 failed, 5 ignored (benchmarks) |

> **PowerShell tip:** If Windows PowerShell execution policy blocks `npm.ps1`, run `npm.cmd run <script>` or invoke Node tools directly (e.g., `node ./node_modules/vitest/vitest.mjs run`).

### Coverage Summary
- **Frontend (`src/test/`)**: `ActivityPage`, `CommandPalette`, `DuplicatesPage`, `ExportReportModal`, `FoldersPage`, `InsightsPage`, `OverviewPage`, `PhotoLibraryPage`, `ScanPopup`, `TimelinePage`.
- **Rust (`src-tauri/src/`)**: `db::tests`, `roots::tests`, `scanner::tests`, `sync::tests`, `thumbnails::tests`, `metadata::tests`, `library::tests`, and `sec_tests` (all running against isolated temporary directories and SQLite DBs).

### Large-Library Scalability Benchmarks (`#[ignore]`)
```bash
cargo test --manifest-path src-tauri/Cargo.toml --release bench_001 -- --ignored --nocapture
cargo test --manifest-path src-tauri/Cargo.toml --release bench_scalability_1k -- --ignored --nocapture
cargo test --manifest-path src-tauri/Cargo.toml --release bench_scalability_10k -- --ignored --nocapture
cargo test --manifest-path src-tauri/Cargo.toml --release bench_scalability_50k -- --ignored --nocapture
cargo test --manifest-path src-tauri/Cargo.toml --release bench_scalability_100k -- --ignored --nocapture
```

### Manual E2E Checklist (`npm run tauri dev`)
- [ ] **Boot & Navigation**: Launch app, switch across all 8 sidebar views, test `Ctrl+K` and `Alt+1..8` with 0 console errors.
- [ ] **Theme Persistence**: Switch Light → Dark → System and reload; verify persistence.
- [ ] **Scan Root Lifecycle**: Add folder via native picker, toggle enabled/disabled, rename label, relocate, and remove root.
- [ ] **Live Scan UX**: Start Quick and Deep scans from Scan Popup; verify progress bar, pause/resume/cancel, live logs, and automatic Overview refresh.
- [ ] **Lightbox & Explorer**: Open Lightbox (`Space` / click), navigate (`ArrowLeft`/`ArrowRight`), zoom (`+`/`=`/`-`/`0`), close (`Esc`), and click **Reveal in Explorer**.
- [ ] **Windows ACL Edge Case**: Attempt to add a directory with Windows `icacls` read-deny permissions and verify graceful `PermissionDenied` error.
- [ ] **Large / RAW Fixtures**: Verify bounded memory and smooth scrolling with a 10,000+ photo library and large RAW/8000×6000 images.

---

## Keyboard Shortcuts

| Shortcut | Action |
|---|---|
| `Ctrl + K` (or `Cmd + K`) | Open Quick Jump / Command Palette |
| `Alt + 1` – `Alt + 8` | Navigate across Overview, Photo Library, Timeline, Duplicates, Insights, Folders, Activity, Settings |
| `Space` | Open selected photo in Lightbox viewer |
| `ArrowLeft` / `ArrowRight` | Previous / Next photo in Lightbox viewer |
| `+` / `=` / `-` / `0` | Zoom in / Zoom out / Reset zoom in Lightbox viewer |
| `Esc` | Close Lightbox viewer, dialogs, or Command Palette |
