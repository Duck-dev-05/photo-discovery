mod db;
mod error;
mod library;
mod metadata;
mod roots;
mod scanner;
mod sync;
mod thumbnails;
mod ultrahdr;

use crate::db::ActivityEvent;
use crate::error::AppError;
use crate::library::{
    BulkFileOpResult, BulkRecycleResult, CatalogExportRow, DuplicateGroupsResponse,
    FormatBreakdownItem, LibraryFilterCounts, MetadataFilterParams, MetadataInsightsResponse,
    PhotoPageResponse, RecycleDuplicateResult, RenamePhotoResult, TimelineOverviewResponse,
};
use crate::roots::{FolderEntry, LocalDrive, ScanRoot};
use crate::scanner::{
    DropImportResult, ScanCoordinator, ScanEventSink, ScanLogEvent, ScanMode, ScanStatusSnapshot,
};
use crate::sync::{SyncConfig, SyncManager};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

struct ThumbCacheDir(PathBuf);

struct TauriEventSink {
    app: AppHandle,
}

impl ScanEventSink for TauriEventSink {
    fn emit_progress(&self, snapshot: &ScanStatusSnapshot) {
        let _ = self.app.emit("scan:progress", snapshot);
    }
    fn emit_log(&self, entry: &ScanLogEvent) {
        let _ = self.app.emit("scan:log", entry);
    }
    fn emit_finished(&self, snapshot: &ScanStatusSnapshot) {
        let _ = self.app.emit("scan:finished", snapshot);
    }
}

fn mime_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("bmp") => "image/bmp",
        Some("gif") => "image/gif",
        Some("tif") | Some("tiff") => "image/tiff",
        Some("heic") => "image/heic",
        Some("heif") => "image/heif",
        Some("avif") => "image/avif",
        _ => "application/octet-stream",
    }
}

#[tauri::command]
fn get_library_stats(state: tauri::State<db::Db>) -> Result<db::LibraryStats, AppError> {
    state.with_read_conn(|conn| db::library_stats(conn).map_err(AppError::from))
}

#[tauri::command]
fn list_activity_events(
    state: tauri::State<db::Db>,
    limit: Option<usize>,
) -> Result<Vec<ActivityEvent>, AppError> {
    state.with_read_conn(|conn| {
        db::list_activity_events(conn, limit.unwrap_or(20).min(200)).map_err(AppError::from)
    })
}

#[tauri::command]
fn list_scan_sessions(
    state: tauri::State<db::Db>,
    offset: Option<usize>,
    limit: Option<usize>,
) -> Result<Vec<db::ScanSessionRecord>, AppError> {
    state.with_read_conn(|conn| {
        db::list_scan_sessions(conn, offset.unwrap_or(0), limit.unwrap_or(50).min(200))
            .map_err(AppError::from)
    })
}

#[tauri::command]
async fn save_export_file(
    app: tauri::AppHandle,
    default_name: String,
    filter_name: String,
    extension: String,
    bytes: Vec<u8>,
) -> Result<Option<String>, AppError> {
    let picked = tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_file_name(&default_name)
            .add_filter(&filter_name, &[extension.as_str()])
            .blocking_save_file()
    })
    .await
    .map_err(|e| AppError::Internal(e.to_string()))?;

    let Some(file_path) = picked else {
        return Ok(None);
    };

    let path_buf = file_path
        .into_path()
        .map_err(|e| AppError::InvalidPath(e.to_string()))?;
    std::fs::write(&path_buf, &bytes)
        .map_err(|e| AppError::Internal(format!("Failed to write export file: {}", e)))?;

    Ok(Some(path_buf.to_string_lossy().into_owned()))
}

#[tauri::command]
async fn pick_folder(app: tauri::AppHandle) -> Result<Option<String>, AppError> {
    let picked =
        tauri::async_runtime::spawn_blocking(move || app.dialog().file().blocking_pick_folder())
            .await
            .map_err(|e| AppError::Internal(e.to_string()))?;

    match picked {
        Some(file_path) => {
            let path_buf = file_path
                .into_path()
                .map_err(|e| AppError::InvalidPath(e.to_string()))?;
            Ok(Some(path_buf.to_string_lossy().into_owned()))
        }
        None => Ok(None),
    }
}

#[tauri::command]
fn list_local_drives() -> Vec<LocalDrive> {
    roots::list_local_drives()
}

#[tauri::command]
fn list_scan_roots(state: tauri::State<db::Db>) -> Result<Vec<ScanRoot>, AppError> {
    state.with_read_conn(roots::list_scan_roots)
}

#[tauri::command]
fn import_dropped_paths(
    state: tauri::State<db::Db>,
    sync_manager: tauri::State<Arc<SyncManager>>,
    paths: Vec<String>,
) -> Result<DropImportResult, AppError> {
    let mut conn = state
        .conn
        .lock()
        .map_err(|e| AppError::Internal(e.to_string()))?;
    let result = scanner::import_dropped_paths(&mut conn, &paths)?;
    drop(conn);

    for root in &result.added_roots {
        sync_manager.notify_root_added(root.id);
    }
    if !result.already_monitored_roots.is_empty() {
        sync_manager.enqueue_roots(&result.already_monitored_roots, ScanMode::Incremental, true);
    }

    Ok(result)
}

#[tauri::command]
fn add_scan_root(
    state: tauri::State<db::Db>,
    sync_manager: tauri::State<Arc<SyncManager>>,
    path: String,
    label: Option<String>,
) -> Result<ScanRoot, AppError> {
    let conn = state
        .conn
        .lock()
        .map_err(|e| AppError::Internal(e.to_string()))?;
    let root = roots::add_scan_root(&conn, &path, label.as_deref())?;
    drop(conn);

    // Automatically trigger initial full scan and start monitoring this location
    sync_manager.notify_root_added(root.id);
    Ok(root)
}

#[tauri::command]
fn toggle_scan_root(
    state: tauri::State<db::Db>,
    sync_manager: tauri::State<Arc<SyncManager>>,
    id: i64,
    enabled: bool,
) -> Result<ScanRoot, AppError> {
    let conn = state
        .conn
        .lock()
        .map_err(|e| AppError::Internal(e.to_string()))?;
    let root = roots::toggle_scan_root(&conn, id, enabled)?;
    drop(conn);

    sync_manager.notify_roots_changed(if enabled { Some(id) } else { None });
    Ok(root)
}

#[tauri::command]
fn update_scan_root_label(
    state: tauri::State<db::Db>,
    id: i64,
    label: String,
) -> Result<ScanRoot, AppError> {
    let conn = state
        .conn
        .lock()
        .map_err(|e| AppError::Internal(e.to_string()))?;
    roots::update_scan_root_label(&conn, id, &label)
}

#[tauri::command]
fn remove_scan_root(
    state: tauri::State<db::Db>,
    sync_manager: tauri::State<Arc<SyncManager>>,
    cache_dir: tauri::State<ThumbCacheDir>,
    id: i64,
) -> Result<(), AppError> {
    let conn = state
        .conn
        .lock()
        .map_err(|e| AppError::Internal(e.to_string()))?;
    roots::remove_scan_root(&conn, id)?;
    drop(conn);

    // Run bounded orphan thumbnail cleanup in the background using a read-only
    // connection so root removal never stalls the UI or holds the writer lock.
    let db_path = state.path.clone();
    let thumb_dir = cache_dir.0.clone();
    std::thread::spawn(move || {
        if let Ok(ro_conn) = db::open_read_only(&db_path) {
            let _ = thumbnails::cleanup_orphaned_thumbnails(&ro_conn, &thumb_dir);
        }
    });

    sync_manager.notify_roots_changed(None);
    Ok(())
}

#[tauri::command]
fn list_folders(
    state: tauri::State<db::Db>,
    root_id: i64,
    parent_id: Option<i64>,
) -> Result<Vec<FolderEntry>, AppError> {
    state.with_read_conn(|conn| roots::list_folders(conn, root_id, parent_id))
}

#[tauri::command]
fn relocate_scan_root(
    state: tauri::State<db::Db>,
    sync_manager: tauri::State<Arc<SyncManager>>,
    id: i64,
    new_path: String,
) -> Result<ScanRoot, AppError> {
    let mut conn = state
        .conn
        .lock()
        .map_err(|e| AppError::Internal(e.to_string()))?;
    let root = roots::relocate_scan_root(&mut conn, id, &new_path)?;
    drop(conn);

    sync_manager.notify_roots_changed(Some(root.id));
    Ok(root)
}

#[tauri::command]
fn get_app_settings(state: tauri::State<db::Db>) -> Result<HashMap<String, String>, AppError> {
    state.with_read_conn(|conn| db::get_all_app_settings(conn).map_err(AppError::from))
}

#[tauri::command]
fn set_app_setting(
    state: tauri::State<db::Db>,
    key: String,
    value: String,
) -> Result<(), AppError> {
    let conn = state
        .conn
        .lock()
        .map_err(|e| AppError::Internal(e.to_string()))?;
    db::set_app_setting(&conn, &key, &value).map_err(AppError::from)
}

#[tauri::command]
fn clear_thumbnail_cache(cache_dir: tauri::State<ThumbCacheDir>) -> Result<usize, AppError> {
    let mut removed = 0usize;
    if cache_dir.0.is_dir()
        && let Ok(entries) = std::fs::read_dir(&cache_dir.0)
    {
        for entry in entries.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            if let Some(name) = p.file_name().and_then(|n| n.to_str())
                && (name.ends_with(".tmp") || thumbnails::is_thumbnail_in_flight(name))
            {
                continue;
            }
            if std::fs::remove_file(&p).is_ok() {
                removed += 1;
            }
        }
    }
    Ok(removed)
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct StorageDiagnostics {
    db_path: String,
    db_size_bytes: u64,
    thumb_cache_path: String,
    thumb_cache_files: u64,
    thumb_cache_bytes: u64,
    thumb_cache_budget_bytes: u64,
    schema_version: i64,
    integrity_ok: bool,
    photo_count: i64,
    folder_count: i64,
    root_count: i64,
    session_count: i64,
}

#[tauri::command]
async fn get_storage_diagnostics(
    state: tauri::State<'_, db::Db>,
    cache_dir: tauri::State<'_, ThumbCacheDir>,
) -> Result<StorageDiagnostics, AppError> {
    let db_path = state.path.clone();
    let thumb_dir = cache_dir.0.clone();

    tauri::async_runtime::spawn_blocking(move || {
        let mut db_size_bytes = std::fs::metadata(&db_path).map(|m| m.len()).unwrap_or(0);
        for suffix in ["-wal", "-shm"] {
            let mut sidecar = db_path.as_os_str().to_os_string();
            sidecar.push(suffix);
            db_size_bytes += std::fs::metadata(PathBuf::from(sidecar))
                .map(|m| m.len())
                .unwrap_or(0);
        }

        let mut thumb_cache_files = 0u64;
        let mut thumb_cache_bytes = 0u64;
        if thumb_dir.is_dir()
            && let Ok(entries) = std::fs::read_dir(&thumb_dir)
        {
            for entry in entries.flatten() {
                if let Ok(meta) = entry.metadata()
                    && meta.is_file()
                {
                    thumb_cache_files += 1;
                    thumb_cache_bytes += meta.len();
                }
            }
        }

        let conn = db::open_read_only(&db_path)?;
        let schema_version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap_or(0);
        let integrity_ok = db::quick_check_database(&conn).unwrap_or(false);
        let photo_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM photos", [], |r| r.get(0))
            .unwrap_or(0);
        let folder_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM folders", [], |r| r.get(0))
            .unwrap_or(0);
        let root_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM scan_roots", [], |r| r.get(0))
            .unwrap_or(0);
        let session_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM scan_sessions", [], |r| r.get(0))
            .unwrap_or(0);

        Ok(StorageDiagnostics {
            db_path: db_path.to_string_lossy().into_owned(),
            db_size_bytes,
            thumb_cache_path: thumb_dir.to_string_lossy().into_owned(),
            thumb_cache_files,
            thumb_cache_bytes,
            thumb_cache_budget_bytes: thumbnails::DEFAULT_THUMB_CACHE_MAX_BYTES,
            schema_version,
            integrity_ok,
            photo_count,
            folder_count,
            root_count,
            session_count,
        })
    })
    .await
    .map_err(|e| AppError::Internal(e.to_string()))?
}

#[tauri::command]
fn open_app_data_folder(app: AppHandle, state: tauri::State<db::Db>) -> Result<(), AppError> {
    let dir = state
        .path
        .parent()
        .ok_or_else(|| AppError::InvalidPath("App data directory unavailable.".into()))?;
    app.opener()
        .open_path(dir.to_string_lossy().into_owned(), None::<&str>)
        .map_err(|e| AppError::Internal(format!("Could not open app data folder: {}", e)))
}

#[tauri::command]
async fn vacuum_database(state: tauri::State<'_, db::Db>) -> Result<(), AppError> {
    state.drain_read_pool();
    let db_path = state.path.clone();
    // Hold the writer mutex only during the blocking VACUUM on a background thread
    let conn_guard = state
        .conn
        .lock()
        .map_err(|e| AppError::Internal(e.to_string()))?;
    drop(conn_guard);
    tauri::async_runtime::spawn_blocking(move || {
        let conn = rusqlite::Connection::open(&db_path)?;
        conn.execute_batch("PRAGMA busy_timeout = 5000;")?;
        db::vacuum_database(&conn).map_err(AppError::from)?;
        let ok = db::quick_check_database(&conn).map_err(AppError::from)?;
        if !ok {
            return Err(AppError::Internal(
                "SQLite integrity check reported an issue after VACUUM.".into(),
            ));
        }
        Ok(())
    })
    .await
    .map_err(|e| AppError::Internal(e.to_string()))?
}

#[tauri::command]
fn queue_scan_roots(
    sync_manager: tauri::State<Arc<SyncManager>>,
    root_ids: Vec<i64>,
) -> Result<(), AppError> {
    if !root_ids.is_empty() {
        sync_manager.enqueue_roots(&root_ids, ScanMode::Incremental, true);
    }
    Ok(())
}

#[tauri::command]
fn set_custom_exclusions(
    state: tauri::State<db::Db>,
    sync_manager: tauri::State<Arc<SyncManager>>,
    exclusions: Vec<String>,
) -> Result<(), AppError> {
    if let Ok(json) = serde_json::to_string(&exclusions)
        && let Ok(conn) = state.conn.lock()
    {
        let _ = db::set_app_setting(&conn, "custom_exclusions", &json);
    }
    sync_manager.set_custom_exclusions(exclusions);
    Ok(())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn start_scan(
    app: AppHandle,
    db: tauri::State<db::Db>,
    cache_dir: tauri::State<ThumbCacheDir>,
    coordinator: tauri::State<Arc<ScanCoordinator>>,
    sync_manager: tauri::State<Arc<SyncManager>>,
    root_ids: Option<Vec<i64>>,
    custom_exclusions: Option<Vec<String>>,
    scan_mode: Option<ScanMode>,
) -> Result<ScanStatusSnapshot, AppError> {
    coordinator.try_acquire()?;
    let db_path = db.path.clone();
    let thumb_dir = cache_dir.0.clone();
    let coord = coordinator.inner().clone();
    let sink: Arc<dyn ScanEventSink> = Arc::new(TauriEventSink { app });
    let exclusions = custom_exclusions.unwrap_or_default();
    let mode = scan_mode.unwrap_or(ScanMode::Quick);
    if !exclusions.is_empty()
        && let Ok(json) = serde_json::to_string(&exclusions)
        && let Ok(conn) = db.conn.lock()
    {
        let _ = db::set_app_setting(&conn, "custom_exclusions", &json);
    }
    sync_manager.set_custom_exclusions(exclusions.clone());
    let sync_mgr = sync_manager.inner().clone();
    let manual_started = std::time::Instant::now();
    let covered_roots = root_ids.clone();

    std::thread::spawn(move || {
        if let Ok(snap) = scanner::run_scan_blocking_with_options(
            db_path,
            coord,
            sink,
            root_ids,
            exclusions,
            mode,
            Some(thumb_dir),
        ) && snap.state == "completed"
        {
            sync_mgr.notify_manual_scan_finished(covered_roots.as_deref(), manual_started);
        }
    });

    Ok(coordinator.snapshot())
}

#[tauri::command]
fn pause_scan(
    app: AppHandle,
    coordinator: tauri::State<Arc<ScanCoordinator>>,
) -> Result<ScanStatusSnapshot, AppError> {
    let snap = coordinator.pause()?;
    let _ = app.emit("scan:progress", &snap);
    Ok(snap)
}

#[tauri::command]
fn resume_scan(
    app: AppHandle,
    coordinator: tauri::State<Arc<ScanCoordinator>>,
) -> Result<ScanStatusSnapshot, AppError> {
    let snap = coordinator.resume()?;
    let _ = app.emit("scan:progress", &snap);
    Ok(snap)
}

#[tauri::command]
fn cancel_scan(
    coordinator: tauri::State<Arc<ScanCoordinator>>,
) -> Result<ScanStatusSnapshot, AppError> {
    coordinator.cancel()
}

#[tauri::command]
fn get_scan_status(
    coordinator: tauri::State<Arc<ScanCoordinator>>,
) -> Result<ScanStatusSnapshot, AppError> {
    Ok(coordinator.snapshot())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn list_photos(
    state: tauri::State<db::Db>,
    query: Option<String>,
    filter: Option<String>,
    sort: Option<String>,
    root_id: Option<i64>,
    folder_id: Option<i64>,
    camera: Option<String>,
    lens: Option<String>,
    editing_software: Option<String>,
    hdr_status: Option<String>,
    metadata_status: Option<String>,
    date_from: Option<i64>,
    date_to: Option<i64>,
    limit: Option<usize>,
    offset: Option<usize>,
    cursor: Option<String>,
    include_counts: Option<bool>,
) -> Result<PhotoPageResponse, AppError> {
    let meta_filters = MetadataFilterParams {
        camera: camera.as_deref(),
        lens: lens.as_deref(),
        editing_software: editing_software.as_deref(),
        hdr_status: hdr_status.as_deref(),
        metadata_status: metadata_status.as_deref(),
        date_from,
        date_to,
    };
    state.with_read_conn(|conn| {
        library::list_photos_with_filters(
            conn,
            query.as_deref(),
            filter.as_deref(),
            sort.as_deref(),
            root_id,
            folder_id,
            limit.unwrap_or(60),
            offset.unwrap_or(0),
            cursor.as_deref(),
            include_counts,
            &meta_filters,
        )
    })
}

#[tauri::command]
fn get_timeline_buckets(
    state: tauri::State<db::Db>,
    today_month: Option<u32>,
    today_day: Option<u32>,
) -> Result<TimelineOverviewResponse, AppError> {
    state.with_read_conn(|conn| library::get_timeline_buckets(conn, today_month, today_day))
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn list_catalog_export_rows(
    state: tauri::State<db::Db>,
    scope: String,
    query: Option<String>,
    filter: Option<String>,
    root_id: Option<i64>,
    folder_id: Option<i64>,
    camera: Option<String>,
    lens: Option<String>,
    editing_software: Option<String>,
    hdr_status: Option<String>,
    metadata_status: Option<String>,
    date_from: Option<i64>,
    date_to: Option<i64>,
) -> Result<Vec<CatalogExportRow>, AppError> {
    let meta_filters = MetadataFilterParams {
        camera: camera.as_deref(),
        lens: lens.as_deref(),
        editing_software: editing_software.as_deref(),
        hdr_status: hdr_status.as_deref(),
        metadata_status: metadata_status.as_deref(),
        date_from,
        date_to,
    };
    state.with_read_conn(|conn| {
        library::list_catalog_export_rows(
            conn,
            &scope,
            query.as_deref(),
            filter.as_deref(),
            root_id,
            folder_id,
            &meta_filters,
        )
    })
}

#[tauri::command]
fn list_duplicate_groups(
    state: tauri::State<db::Db>,
    offset: Option<usize>,
    limit: Option<usize>,
    root_id: Option<i64>,
    sort: Option<String>,
) -> Result<DuplicateGroupsResponse, AppError> {
    state.with_read_conn(|conn| {
        library::list_duplicate_groups(
            conn,
            offset.unwrap_or(0),
            limit.unwrap_or(20),
            root_id,
            sort.as_deref(),
        )
    })
}

#[tauri::command]
fn get_metadata_insights(
    state: tauri::State<db::Db>,
) -> Result<MetadataInsightsResponse, AppError> {
    state.with_read_conn(library::get_metadata_insights)
}

#[tauri::command]
fn toggle_favorite(state: tauri::State<db::Db>, photo_id: i64) -> Result<bool, AppError> {
    let conn = state
        .conn
        .lock()
        .map_err(|e| AppError::Internal(e.to_string()))?;
    library::toggle_favorite(&conn, photo_id)
}

#[tauri::command]
fn bulk_set_favorite(
    state: tauri::State<db::Db>,
    photo_ids: Vec<i64>,
    favorite: bool,
) -> Result<usize, AppError> {
    let mut conn = state
        .conn
        .lock()
        .map_err(|e| AppError::Internal(e.to_string()))?;
    library::bulk_set_favorite(&mut conn, &photo_ids, favorite)
}

#[tauri::command]
fn get_library_filter_counts(state: tauri::State<db::Db>) -> Result<LibraryFilterCounts, AppError> {
    state.with_read_conn(library::get_filter_counts)
}

#[tauri::command]
fn get_format_breakdown(state: tauri::State<db::Db>) -> Result<Vec<FormatBreakdownItem>, AppError> {
    state.with_read_conn(library::get_format_breakdown)
}

#[tauri::command]
fn get_photo_metadata(
    state: tauri::State<db::Db>,
    photo_id: i64,
) -> Result<metadata::RichPhotoMetadata, AppError> {
    let (path, status, json_opt): (String, String, Option<String>) =
        state.with_read_conn(|conn| {
            conn.query_row(
                "SELECT path, COALESCE(metadata_status, 'not_inspected'), metadata_json FROM photos WHERE id = ?1",
                rusqlite::params![photo_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|_| AppError::NotFound(format!("Photo {} not found.", photo_id)))
        })?;

    if status != "not_inspected"
        && let Some(raw_json) = json_opt
        && let Ok(parsed) = serde_json::from_str::<metadata::RichPhotoMetadata>(&raw_json)
    {
        // If a previously cached row missed EXIF (e.g., Lightroom Classic 15.1 overlapped ExifIFD),
        // re-extract strictly read-only on demand so the user immediately sees full camera metadata.
        let has_exif_or_raw = parsed.sources.iter().any(|s| s == "EXIF" || s == "RAW");
        if parsed.capture_device.is_some() || has_exif_or_raw {
            return Ok(parsed);
        }
    }

    // Legacy or incomplete row: extract strictly read-only on demand without modifying original file,
    // and asynchronously persist back to SQLite when extraction succeeds (3.2.7).
    let intel = metadata::extract_rich_metadata(Path::new(&path), None);
    if intel.rich.extraction_status != metadata::ExtractionStatus::Failed {
        let db_path = state.path.clone();
        let meta_status = intel.rich.extraction_status.as_str().to_string();
        let hdr_status = intel
            .rich
            .hdr
            .as_ref()
            .map(|h| h.status.as_str())
            .unwrap_or("unknown")
            .to_string();
        let meta_json = intel.metadata_json();
        let width = intel.width;
        let height = intel.height;
        let camera = intel.camera.clone();
        let lens = intel.lens.clone();
        let taken_at = intel.taken_at;
        let editing_software = intel.editing_software.clone();
        std::thread::spawn(move || {
            if let Ok(conn) = rusqlite::Connection::open(&db_path) {
                let _ = conn.execute_batch("PRAGMA busy_timeout = 5000;");
                let _ = conn.execute(
                    "UPDATE photos
                     SET width = COALESCE(?1, width),
                         height = COALESCE(?2, height),
                         camera = COALESCE(?3, camera),
                         lens = COALESCE(?4, lens),
                         taken_at = COALESCE(?5, taken_at),
                         editing_software = COALESCE(?6, editing_software),
                         metadata_status = ?7,
                         hdr_status = ?8,
                         metadata_json = ?9
                     WHERE id = ?10",
                    rusqlite::params![
                        width,
                        height,
                        camera,
                        lens,
                        taken_at,
                        editing_software,
                        meta_status,
                        hdr_status,
                        meta_json,
                        photo_id,
                    ],
                );
            }
        });
    }
    Ok(intel.rich)
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ReextractMetadataResult {
    metadata: metadata::RichPhotoMetadata,
    width: Option<i64>,
    height: Option<i64>,
    camera: Option<String>,
    lens: Option<String>,
    taken_at: Option<i64>,
    editing_software: Option<String>,
    metadata_status: String,
}

fn reextract_photo_metadata_in_conn(
    conn: &rusqlite::Connection,
    photo_id: i64,
) -> Result<ReextractMetadataResult, AppError> {
    let path: String = conn
        .query_row(
            "SELECT path FROM photos WHERE id = ?1",
            rusqlite::params![photo_id],
            |r| r.get(0),
        )
        .map_err(|_| AppError::NotFound(format!("Photo {} not found.", photo_id)))?;

    let file_path = Path::new(&path);
    if !file_path.exists() {
        return Err(AppError::NotFound(format!(
            "Photo file is unavailable on disk: {}",
            path
        )));
    }

    let intel = metadata::extract_rich_metadata(file_path, None);
    if intel.rich.extraction_status == metadata::ExtractionStatus::Failed {
        return Err(AppError::Internal(
            "Could not extract metadata from image file; existing cached metadata was preserved."
                .into(),
        ));
    }
    let metadata_status = intel.rich.extraction_status.as_str().to_string();
    let hdr_status = intel
        .rich
        .hdr
        .as_ref()
        .map(|h| h.status.as_str())
        .unwrap_or("unknown")
        .to_string();
    let metadata_json = intel.metadata_json();

    conn.execute(
        "UPDATE photos
         SET width = COALESCE(?1, width),
             height = COALESCE(?2, height),
             camera = ?3,
             lens = ?4,
             taken_at = COALESCE(?5, taken_at),
             editing_software = ?6,
             metadata_status = ?7,
             hdr_status = ?8,
             metadata_json = ?9
         WHERE id = ?10",
        rusqlite::params![
            intel.width,
            intel.height,
            intel.camera,
            intel.lens,
            intel.taken_at,
            intel.editing_software,
            metadata_status,
            hdr_status,
            metadata_json,
            photo_id,
        ],
    )?;

    let (width, height, taken_at): (Option<i64>, Option<i64>, Option<i64>) = conn.query_row(
        "SELECT width, height, taken_at FROM photos WHERE id = ?1",
        rusqlite::params![photo_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;

    Ok(ReextractMetadataResult {
        metadata: intel.rich,
        width,
        height,
        camera: intel.camera,
        lens: intel.lens,
        taken_at,
        editing_software: intel.editing_software,
        metadata_status,
    })
}

#[tauri::command]
fn reextract_photo_metadata(
    state: tauri::State<db::Db>,
    photo_id: i64,
) -> Result<ReextractMetadataResult, AppError> {
    let conn = state
        .conn
        .lock()
        .map_err(|e| AppError::Internal(e.to_string()))?;
    reextract_photo_metadata_in_conn(&conn, photo_id)
}

fn validate_reveal_path(conn: &rusqlite::Connection, raw_path: &str) -> Result<String, AppError> {
    let p = Path::new(raw_path);
    if !p.exists() {
        return Err(AppError::NotFound(format!("File not found: {}", raw_path)));
    }
    let canonical = std::fs::canonicalize(p)
        .map_err(|e| AppError::InvalidPath(format!("Cannot resolve path '{}': {}", raw_path, e)))?;
    let normalized = roots::normalize_path_str(&canonical.to_string_lossy())?;
    let target_key = roots::path_comparison_key(&normalized);

    let is_indexed_photo: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM photos WHERE path_key = ?1)",
            rusqlite::params![target_key],
            |r| r.get(0),
        )
        .unwrap_or(false);
    if is_indexed_photo {
        return Ok(normalized);
    }

    // Also allow paths inside any registered scan root
    let mut stmt = conn.prepare("SELECT path FROM scan_roots")?;
    let root_paths: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let sep = std::path::MAIN_SEPARATOR;
    let in_registered_root = root_paths.iter().any(|rp| {
        let rk = roots::path_comparison_key(rp);
        if target_key == rk {
            return true;
        }
        let prefix = if rk.ends_with(sep) {
            rk
        } else {
            format!("{}{}", rk, sep)
        };
        target_key.starts_with(&prefix)
    });

    if in_registered_root {
        Ok(normalized)
    } else {
        Err(AppError::PermissionDenied(
            "Path is outside registered photo locations.".into(),
        ))
    }
}

#[cfg(windows)]
fn format_explorer_select_raw_arg(verified_path: &str) -> String {
    // Windows `explorer.exe` fails to parse `"/select,C:\path with spaces\img.jpg"`
    // (which Rust's `.arg(...)` emits whenever the path contains spaces).
    // Placing quotes strictly around the path handles spaces, commas, and Unicode.
    let safe = verified_path.replace('"', "");
    format!("/select,\"{}\"", safe)
}

#[cfg(windows)]
fn move_file_to_windows_recycle_bin(verified_path: &str) -> Result<(), AppError> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHFILEOPSTRUCTW,
        SHFileOperationW,
    };
    use windows::core::PCWSTR;

    // `SHFileOperationW` requires a double-null-terminated UTF-16 path list.
    let mut wide: Vec<u16> = OsStr::new(verified_path).encode_wide().collect();
    wide.push(0);
    wide.push(0);

    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(wide.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT).0 as u16,
        ..Default::default()
    };

    let code = unsafe { SHFileOperationW(&mut op) };
    if code != 0 || op.fAnyOperationsAborted.as_bool() {
        return Err(AppError::Internal(format!(
            "Windows could not move '{}' to the Recycle Bin (code {}).",
            verified_path, code
        )));
    }
    Ok(())
}

/// Move a verified photo path to the OS recoverable trash (Windows Recycle Bin,
/// macOS Trash, or Linux FreeDesktop.org Trash).
fn move_file_to_os_trash(verified_path: &str) -> Result<(), AppError> {
    #[cfg(windows)]
    {
        move_file_to_windows_recycle_bin(verified_path)
    }
    #[cfg(not(windows))]
    {
        trash::delete(verified_path).map_err(|e| {
            AppError::Internal(format!(
                "Could not move '{}' to Trash: {}",
                verified_path, e
            ))
        })
    }
}

fn unique_dest_file_path(dest_dir: &Path, file_name: &str) -> Result<PathBuf, AppError> {
    let candidate = dest_dir.join(file_name);
    if !candidate.exists() {
        return Ok(candidate);
    }
    let stem = Path::new(file_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(file_name);
    let ext = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str());
    for i in 1..10_000 {
        let name = match ext {
            Some(e) if !e.is_empty() => format!("{} ({}).{}", stem, i, e),
            _ => format!("{} ({})", stem, i),
        };
        let p = dest_dir.join(name);
        if !p.exists() {
            return Ok(p);
        }
    }
    Err(AppError::InvalidPath(format!(
        "Too many filename collisions for '{}' in destination folder.",
        file_name
    )))
}

#[tauri::command]
fn rename_photo(
    state: tauri::State<db::Db>,
    coordinator: tauri::State<Arc<ScanCoordinator>>,
    photo_id: i64,
    new_file_name: String,
) -> Result<RenamePhotoResult, AppError> {
    if coordinator.is_running() {
        return Err(AppError::ScanAlreadyRunning(
            "Cannot rename photos while a scan is in progress.".into(),
        ));
    }
    let safe_name = library::validate_new_file_name(&new_file_name)?;
    let verified_old = state.with_read_conn(|conn| {
        let (path, _, _) = library::get_photo_source_info(conn, photo_id)?;
        validate_reveal_path(conn, &path)
    })?;

    let old_path = PathBuf::from(&verified_old);
    let parent = old_path.parent().ok_or_else(|| {
        AppError::InvalidPath("Cannot determine parent folder for this photo.".into())
    })?;

    // Preserve original extension if user omitted it
    let final_name = if Path::new(&safe_name).extension().is_none()
        && let Some(orig_ext) = old_path.extension().and_then(|e| e.to_str())
    {
        format!("{}.{}", safe_name, orig_ext)
    } else {
        safe_name
    };

    if !scanner::is_supported_photo_extension(Path::new(&final_name)) {
        return Err(AppError::UnsupportedFormat(format!(
            "Unsupported photo extension in '{}'. Keep a supported image extension.",
            final_name
        )));
    }

    let new_path = parent.join(&final_name);
    let normalized_new = roots::normalize_path_str(&new_path.to_string_lossy())?;
    if roots::path_comparison_key(&normalized_new) == roots::path_comparison_key(&verified_old) {
        return Err(AppError::InvalidPath(
            "The new file name is identical to the current file name.".into(),
        ));
    }
    if new_path.exists() {
        return Err(AppError::InvalidPath(format!(
            "A file named '{}' already exists in this folder.",
            final_name
        )));
    }

    std::fs::rename(&old_path, &new_path)
        .map_err(|e| AppError::Internal(format!("Failed to rename file: {}", e)))?;

    let mut conn = state
        .conn
        .lock()
        .map_err(|e| AppError::Internal(e.to_string()))?;
    match library::update_renamed_photo_in_db(&mut conn, photo_id, &normalized_new, &final_name) {
        Ok(res) => Ok(res),
        Err(e) => {
            // Compensating disk rollback if SQLite update fails (6.2.3)
            let _ = std::fs::rename(&new_path, &old_path);
            Err(e)
        }
    }
}

#[tauri::command]
async fn copy_photos_to_folder(
    state: tauri::State<'_, db::Db>,
    photo_ids: Vec<i64>,
    dest_dir: String,
) -> Result<BulkFileOpResult, AppError> {
    let dest_norm = roots::normalize_path_str(&dest_dir)?;
    let dest_path = PathBuf::from(&dest_norm);
    if !dest_path.is_dir() {
        return Err(AppError::InvalidPath(
            "Selected destination is not a valid folder.".into(),
        ));
    }

    let items = state.with_read_conn(|conn| {
        let rows = library::get_photos_basic_info(conn, &photo_ids)?;
        let mut verified = Vec::with_capacity(rows.len());
        for (id, folder_id, path, file_name, size_bytes) in rows {
            if let Ok(vp) = validate_reveal_path(conn, &path) {
                verified.push((id, folder_id, vp, file_name, size_bytes));
            }
        }
        Ok(verified)
    })?;

    tauri::async_runtime::spawn_blocking(move || {
        let mut succeeded = 0usize;
        let mut skipped = 0usize;
        let mut errors = Vec::new();

        for (_, _, src_str, file_name, _) in items {
            let target = match unique_dest_file_path(&dest_path, &file_name) {
                Ok(p) => p,
                Err(e) => {
                    skipped += 1;
                    errors.push(format!("{}: {}", file_name, e));
                    continue;
                }
            };
            match std::fs::copy(&src_str, &target) {
                Ok(_) => succeeded += 1,
                Err(e) => {
                    skipped += 1;
                    errors.push(format!("{}: {}", file_name, e));
                }
            }
        }

        Ok(BulkFileOpResult {
            succeeded,
            skipped,
            dest_dir: dest_norm,
            moved_ids: Vec::new(),
            errors,
        })
    })
    .await
    .map_err(|e| AppError::Internal(e.to_string()))?
}

#[tauri::command]
async fn move_photos_to_folder(
    state: tauri::State<'_, db::Db>,
    coordinator: tauri::State<'_, Arc<ScanCoordinator>>,
    sync_manager: tauri::State<'_, Arc<SyncManager>>,
    photo_ids: Vec<i64>,
    dest_dir: String,
) -> Result<BulkFileOpResult, AppError> {
    if coordinator.is_running() {
        return Err(AppError::ScanAlreadyRunning(
            "Cannot move photos while a scan is in progress.".into(),
        ));
    }
    let dest_norm = roots::normalize_path_str(&dest_dir)?;
    let dest_path = PathBuf::from(&dest_norm);
    if !dest_path.is_dir() {
        return Err(AppError::InvalidPath(
            "Selected destination is not a valid folder.".into(),
        ));
    }

    let items = state.with_read_conn(|conn| {
        let rows = library::get_photos_basic_info(conn, &photo_ids)?;
        let mut verified = Vec::with_capacity(rows.len());
        for (id, folder_id, path, file_name, size_bytes) in rows {
            if let Ok(vp) = validate_reveal_path(conn, &path) {
                verified.push((id, folder_id, vp, file_name, size_bytes));
            }
        }
        Ok(verified)
    })?;

    let dest_norm_bg = dest_norm.clone();
    let (moved_records, skipped, errors) = tauri::async_runtime::spawn_blocking(move || {
        let mut moved_records: Vec<(i64, i64, String, String)> = Vec::new();
        let mut skipped = 0usize;
        let mut errors = Vec::new();

        for (id, old_folder_id, src_str, file_name, _) in items {
            let src_path = PathBuf::from(&src_str);
            if let Some(parent) = src_path.parent()
                && roots::path_comparison_key(&parent.to_string_lossy())
                    == roots::path_comparison_key(&dest_norm_bg)
            {
                skipped += 1;
                continue;
            }
            let target = match unique_dest_file_path(&dest_path, &file_name) {
                Ok(p) => p,
                Err(e) => {
                    skipped += 1;
                    errors.push(format!("{}: {}", file_name, e));
                    continue;
                }
            };
            let final_name = target
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&file_name)
                .to_string();

            let move_res = std::fs::rename(&src_path, &target).or_else(|_| {
                // Cross-drive move fallback: copy then remove original
                std::fs::copy(&src_path, &target)?;
                std::fs::remove_file(&src_path)
            });

            match move_res {
                Ok(()) => {
                    let norm_target = roots::normalize_path_str(&target.to_string_lossy())
                        .unwrap_or_else(|_| target.to_string_lossy().into_owned());
                    moved_records.push((id, old_folder_id, norm_target, final_name));
                }
                Err(e) => {
                    skipped += 1;
                    errors.push(format!("{}: {}", file_name, e));
                }
            }
        }
        (moved_records, skipped, errors)
    })
    .await
    .map_err(|e| AppError::Internal(e.to_string()))?;

    let mut succeeded = 0usize;
    let mut moved_ids = Vec::new();
    let mut any_root_pruned = false;
    {
        let mut conn = state
            .conn
            .lock()
            .map_err(|e| AppError::Internal(e.to_string()))?;
        for (id, old_folder_id, norm_target, final_name) in moved_records {
            if library::apply_moved_photo_in_db(
                &mut conn,
                id,
                old_folder_id,
                &norm_target,
                &final_name,
                &dest_norm,
            )? {
                any_root_pruned = true;
            }
            succeeded += 1;
            moved_ids.push(id);
        }
    }

    if any_root_pruned {
        sync_manager.notify_roots_changed(None);
    }

    Ok(BulkFileOpResult {
        succeeded,
        skipped,
        dest_dir: dest_norm,
        moved_ids,
        errors,
    })
}

#[tauri::command]
async fn recycle_photos(
    state: tauri::State<'_, db::Db>,
    coordinator: tauri::State<'_, Arc<ScanCoordinator>>,
    sync_manager: tauri::State<'_, Arc<SyncManager>>,
    photo_ids: Vec<i64>,
    delete_from_disk: Option<bool>,
) -> Result<BulkRecycleResult, AppError> {
    if coordinator.is_running() {
        return Err(AppError::ScanAlreadyRunning(
            "Cannot delete photos while a scan is in progress.".into(),
        ));
    }
    if photo_ids.is_empty() {
        return Ok(BulkRecycleResult {
            deleted_ids: Vec::new(),
            freed_bytes: 0,
            failed_count: 0,
        });
    }

    let remove_disk = delete_from_disk.unwrap_or(true);

    if !remove_disk {
        let items = state.with_read_conn(|conn| library::get_photos_basic_info(conn, &photo_ids))?;
        let entries: Vec<(i64, i64, i64)> = items
            .iter()
            .map(|(id, folder_id, _, _, size_bytes)| (*id, *folder_id, *size_bytes))
            .collect();
        let deleted_ids: Vec<i64> = entries.iter().map(|(id, _, _)| *id).collect();
        let (freed_bytes, removed_roots) = {
            let mut conn = state
                .conn
                .lock()
                .map_err(|e| AppError::Internal(e.to_string()))?;
            library::remove_photos_from_db(
                &mut conn,
                &entries,
                "photos_removed_from_app",
                &format!(
                    "Removed {} {} from app catalog (kept on disk)",
                    deleted_ids.len(),
                    if deleted_ids.len() == 1 {
                        "photo"
                    } else {
                        "photos"
                    }
                ),
            )?
        };
        if removed_roots > 0 {
            sync_manager.notify_roots_changed(None);
        }
        return Ok(BulkRecycleResult {
            deleted_ids,
            freed_bytes,
            failed_count: 0,
        });
    }

    let items = state.with_read_conn(|conn| {
        let rows = library::get_photos_basic_info(conn, &photo_ids)?;
        let mut verified = Vec::with_capacity(rows.len());
        for (id, folder_id, path, file_name, size_bytes) in rows {
            if let Ok(vp) = validate_reveal_path(conn, &path) {
                verified.push((id, folder_id, vp, file_name, size_bytes));
            }
        }
        Ok(verified)
    })?;

    let initial_failed = photo_ids.len().saturating_sub(items.len());
    let (recycled_entries, deleted_ids, failed_count) =
        tauri::async_runtime::spawn_blocking(move || {
            let mut recycled_entries: Vec<(i64, i64, i64)> = Vec::new();
            let mut deleted_ids: Vec<i64> = Vec::new();
            let mut failed_count = initial_failed;

            for (id, folder_id, verified_path, _, size_bytes) in items {
                let res = move_file_to_os_trash(&verified_path);

                if res.is_ok() {
                    recycled_entries.push((id, folder_id, size_bytes));
                    deleted_ids.push(id);
                } else {
                    failed_count += 1;
                }
            }
            (recycled_entries, deleted_ids, failed_count)
        })
        .await
        .map_err(|e| AppError::Internal(e.to_string()))?;

    let (freed_bytes, removed_roots) = {
        let mut conn = state
            .conn
            .lock()
            .map_err(|e| AppError::Internal(e.to_string()))?;
        library::remove_photos_from_db(
            &mut conn,
            &recycled_entries,
            "photos_recycled",
            &format!(
                "Moved {} {} to Recycle Bin",
                deleted_ids.len(),
                if deleted_ids.len() == 1 {
                    "photo"
                } else {
                    "photos"
                }
            ),
        )?
    };
    if removed_roots > 0 {
        sync_manager.notify_roots_changed(None);
    }

    Ok(BulkRecycleResult {
        deleted_ids,
        freed_bytes,
        failed_count,
    })
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn delete_all_matching_photos(
    state: tauri::State<'_, db::Db>,
    coordinator: tauri::State<'_, Arc<ScanCoordinator>>,
    sync_manager: tauri::State<'_, Arc<SyncManager>>,
    query: Option<String>,
    filter: Option<String>,
    root_id: Option<i64>,
    folder_id: Option<i64>,
    camera: Option<String>,
    lens: Option<String>,
    editing_software: Option<String>,
    hdr_status: Option<String>,
    metadata_status: Option<String>,
    date_from: Option<i64>,
    date_to: Option<i64>,
    delete_from_disk: Option<bool>,
) -> Result<BulkRecycleResult, AppError> {
    if coordinator.is_running() {
        return Err(AppError::ScanAlreadyRunning(
            "Cannot delete photos while a scan is in progress.".into(),
        ));
    }
    let remove_disk = delete_from_disk.unwrap_or(false);
    let meta_filters = MetadataFilterParams {
        camera: camera.as_deref(),
        lens: lens.as_deref(),
        editing_software: editing_software.as_deref(),
        hdr_status: hdr_status.as_deref(),
        metadata_status: metadata_status.as_deref(),
        date_from,
        date_to,
    };

    let matched = state.with_read_conn(|conn| {
        let rows = library::list_matching_photo_entries(
            conn,
            query.as_deref(),
            filter.as_deref(),
            root_id,
            folder_id,
            &meta_filters,
        )?;
        if !remove_disk {
            return Ok(rows
                .into_iter()
                .map(|(id, fid, path, sz)| (id, fid, path, sz, true))
                .collect::<Vec<_>>());
        }
        let mut verified = Vec::with_capacity(rows.len());
        for (id, fid, path, sz) in rows {
            match validate_reveal_path(conn, &path) {
                Ok(vp) => verified.push((id, fid, vp, sz, true)),
                Err(_) => verified.push((id, fid, path, sz, false)),
            }
        }
        Ok(verified)
    })?;

    if matched.is_empty() {
        return Ok(BulkRecycleResult {
            deleted_ids: Vec::new(),
            freed_bytes: 0,
            failed_count: 0,
        });
    }

    let (entries, deleted_ids, failed_count) = tauri::async_runtime::spawn_blocking(move || {
        let mut entries: Vec<(i64, i64, i64)> = Vec::new();
        let mut deleted_ids: Vec<i64> = Vec::new();
        let mut failed_count = 0usize;

        if !remove_disk {
            for (id, fid, _, sz, _) in matched {
                entries.push((id, fid, sz));
                deleted_ids.push(id);
            }
        } else {
            for (id, fid, verified_path, sz, is_valid) in matched {
                if !is_valid {
                    failed_count += 1;
                    continue;
                }
                let res = move_file_to_os_trash(&verified_path);
                if res.is_ok() {
                    entries.push((id, fid, sz));
                    deleted_ids.push(id);
                } else {
                    failed_count += 1;
                }
            }
        }
        (entries, deleted_ids, failed_count)
    })
    .await
    .map_err(|e| AppError::Internal(e.to_string()))?;

    let (freed_bytes, removed_roots) = {
        let mut conn = state
            .conn
            .lock()
            .map_err(|e| AppError::Internal(e.to_string()))?;
        library::remove_photos_from_db(
            &mut conn,
            &entries,
            if remove_disk {
                "photos_recycled"
            } else {
                "photos_removed_from_app"
            },
            &if remove_disk {
                format!("Moved {} photos to Recycle Bin (Delete All)", deleted_ids.len())
            } else {
                format!(
                    "Removed {} photos from app catalog (Remove All, kept on disk)",
                    deleted_ids.len()
                )
            },
        )?
    };
    if removed_roots > 0 {
        sync_manager.notify_roots_changed(None);
    }

    Ok(BulkRecycleResult {
        deleted_ids,
        freed_bytes,
        failed_count,
    })
}

struct DuplicateHashGuard {
    hash: String,
}

fn duplicate_delete_lock_state()
-> &'static (std::sync::Mutex<std::collections::HashSet<String>>, std::sync::Condvar) {
    static LOCK: std::sync::OnceLock<(
        std::sync::Mutex<std::collections::HashSet<String>>,
        std::sync::Condvar,
    )> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| {
        (
            std::sync::Mutex::new(std::collections::HashSet::new()),
            std::sync::Condvar::new(),
        )
    })
}

impl DuplicateHashGuard {
    fn acquire(hash: String) -> Self {
        let (lock, cvar) = duplicate_delete_lock_state();
        let mut guard = lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while guard.contains(&hash) {
            guard = cvar
                .wait(guard)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        guard.insert(hash.clone());
        Self { hash }
    }
}

impl Drop for DuplicateHashGuard {
    fn drop(&mut self) {
        let (lock, cvar) = duplicate_delete_lock_state();
        let mut guard = lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.remove(&self.hash);
        cvar.notify_all();
    }
}

#[tauri::command]
fn move_duplicate_to_recycle_bin(
    state: tauri::State<db::Db>,
    coordinator: tauri::State<Arc<ScanCoordinator>>,
    photo_id: i64,
    delete_from_disk: Option<bool>,
) -> Result<RecycleDuplicateResult, AppError> {
    if coordinator.is_running() {
        return Err(AppError::ScanAlreadyRunning(
            "Cannot delete duplicate photos while a scan is in progress.".into(),
        ));
    }
    let remove_disk = delete_from_disk.unwrap_or(true);

    // Peek content_hash to acquire per-hash serialization lock, eliminating the
    // TOCTOU race where two concurrent calls could delete the last 2 copies.
    let content_hash = state.with_read_conn(|conn| {
        let (_, hash_opt, _) = library::get_photo_source_info(conn, photo_id)?;
        hash_opt
            .filter(|h| !h.trim().is_empty())
            .ok_or_else(|| {
                AppError::InvalidPath(
                    "This photo does not have a verified duplicate hash and cannot be deleted here."
                        .into(),
                )
            })
    })?;
    let _hash_guard = DuplicateHashGuard::acquire(content_hash);

    // Re-validate sibling_count >= 1 under the per-hash lock before touching disk.
    let (candidate, verified_path) = state.with_read_conn(|conn| {
        let candidate = library::get_duplicate_delete_candidate(conn, photo_id)?;
        let verified = if remove_disk {
            Some(validate_reveal_path(conn, &candidate.path)?)
        } else {
            None
        };
        Ok((candidate, verified))
    })?;

    if let Some(vp) = verified_path {
        move_file_to_os_trash(&vp)?;
    }

    let mut conn = state
        .conn
        .lock()
        .map_err(|e| AppError::Internal(e.to_string()))?;
    library::remove_recycled_duplicate_from_db(&mut conn, &candidate, remove_disk)
}

#[tauri::command]
fn reveal_in_explorer(
    app: AppHandle,
    state: tauri::State<db::Db>,
    path: String,
) -> Result<(), AppError> {
    let verified_path = state.with_read_conn(|conn| validate_reveal_path(conn, &path))?;

    // Primary path: native OS Shell API (`SHOpenFolderAndSelectItems` on Windows)
    // via `tauri_plugin_opener`, which reliably opens the exact folder and selects
    // the file even with spaces, commas, or Unicode characters in the path.
    if app.opener().reveal_item_in_dir(&verified_path).is_ok() {
        return Ok(());
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("explorer.exe")
            .raw_arg(format_explorer_select_raw_arg(&verified_path))
            .spawn()
            .map_err(|e| AppError::Internal(format!("Failed to open Explorer: {}", e)))?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg("-R")
            .arg(&verified_path)
            .spawn()
            .map_err(|e| AppError::Internal(format!("Failed to open Finder: {}", e)))?;
        Ok(())
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let target_dir = Path::new(&verified_path)
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from(&verified_path));
        std::process::Command::new("xdg-open")
            .arg(&target_dir)
            .spawn()
            .map_err(|e| AppError::Internal(format!("Failed to open file manager: {}", e)))?;
        Ok(())
    }

    #[cfg(not(any(windows, unix)))]
    {
        Err(AppError::Internal(
            "Failed to reveal file in system file manager.".into(),
        ))
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .register_asynchronous_uri_scheme_protocol("picturescan", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            let uri_path = request.uri().path().to_string();

            tauri::async_runtime::spawn_blocking(move || {
                let parts: Vec<&str> = uri_path.trim_matches('/').split('/').collect();
                let response = (|| -> Result<(Vec<u8>, &'static str), u16> {
                    if parts.len() != 2 {
                        return Err(400);
                    }
                    let kind = parts[0];
                    let photo_id: i64 = parts[1].parse().map_err(|_| 400u16)?;

                    let db = app.state::<db::Db>();
                    let cache = app.state::<ThumbCacheDir>();
                    let (source_path, content_hash, modified_at) = db
                        .with_read_conn(|conn| library::get_photo_source_info(conn, photo_id))
                        .map_err(|_| 404u16)?;

                    match kind {
                        "thumb" => {
                            let res = thumbnails::get_or_generate_thumbnail(
                                &cache.0,
                                Path::new(&source_path),
                                content_hash.as_deref(),
                                modified_at,
                            )
                            .map_err(|_| 404u16)?;
                            let bytes = std::fs::read(&res.path).map_err(|_| 500u16)?;
                            Ok((bytes, "image/jpeg"))
                        }
                        "photo" => {
                            let p = Path::new(&source_path);
                            if thumbnails::needs_transcoded_preview(p) {
                                let bytes =
                                    thumbnails::render_web_preview_jpeg(p).map_err(|_| 404u16)?;
                                Ok((bytes, "image/jpeg"))
                            } else {
                                let bytes = std::fs::read(p).map_err(|_| 404u16)?;
                                Ok((bytes, mime_for_path(p)))
                            }
                        }
                        _ => Err(404),
                    }
                })();

                match response {
                    Ok((bytes, mime)) => {
                        let resp = tauri::http::Response::builder()
                            .status(200)
                            .header("Content-Type", mime)
                            .header("Cache-Control", "public, max-age=86400")
                            .body(bytes)
                            .unwrap();
                        responder.respond(resp);
                    }
                    Err(code) => {
                        let resp = tauri::http::Response::builder()
                            .status(code)
                            .body(Vec::new())
                            .unwrap();
                        responder.respond(resp);
                    }
                }
            });
        })
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&dir)?;
            let thumb_dir = dir.join("thumbnails");
            std::fs::create_dir_all(&thumb_dir)?;
            let db_path = dir.join("picturescan.db");
            let database = db::open(&db_path)?;
            let coordinator = Arc::new(ScanCoordinator::new());
            let sink: Arc<dyn ScanEventSink> = Arc::new(TauriEventSink {
                app: app.handle().clone(),
            });
            let sync_manager = SyncManager::new(
                db_path,
                Arc::clone(&coordinator),
                sink,
                SyncConfig::default(),
            );
            sync_manager.set_thumb_cache_dir(thumb_dir.clone());
            sync_manager.start();

            app.manage(database);
            app.manage(ThumbCacheDir(thumb_dir));
            app.manage(coordinator);
            app.manage(sync_manager);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_library_stats,
            list_activity_events,
            list_scan_sessions,
            pick_folder,
            save_export_file,
            list_local_drives,
            list_scan_roots,
            list_folders,
            add_scan_root,
            import_dropped_paths,
            relocate_scan_root,
            toggle_scan_root,
            update_scan_root_label,
            remove_scan_root,
            get_app_settings,
            set_app_setting,
            clear_thumbnail_cache,
            get_storage_diagnostics,
            open_app_data_folder,
            vacuum_database,
            queue_scan_roots,
            set_custom_exclusions,
            start_scan,
            pause_scan,
            resume_scan,
            cancel_scan,
            get_scan_status,
            list_photos,
            list_duplicate_groups,
            get_metadata_insights,
            get_timeline_buckets,
            list_catalog_export_rows,
            get_library_filter_counts,
            toggle_favorite,
            bulk_set_favorite,
            get_format_breakdown,
            get_photo_metadata,
            reextract_photo_metadata,
            reveal_in_explorer,
            move_duplicate_to_recycle_bin,
            rename_photo,
            copy_photos_to_folder,
            move_photos_to_folder,
            recycle_photos,
            delete_all_matching_photos
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app_handle, event| {
            if let tauri::RunEvent::Exit = event
                && let Some(sm) = app_handle.try_state::<Arc<SyncManager>>()
            {
                sm.shutdown();
            }
        });
}

#[cfg(test)]
mod sec_tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEC_COUNTER: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn sec_002_reveal_path_rejects_unindexed_and_allows_root_files() {
        let n = SEC_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("picturescan_sec_002_{}_{}", std::process::id(), n));
        let root_dir = dir.join("allowed");
        let outside_dir = dir.join("outside");
        std::fs::create_dir_all(&root_dir).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();

        let allowed_file = root_dir.join("ok.jpg");
        let outside_file = outside_dir.join("secret.txt");
        std::fs::write(&allowed_file, b"ok").unwrap();
        std::fs::write(&outside_file, b"secret").unwrap();

        let database = db::open(&dir.join("test.db")).unwrap();
        let conn = database.conn.lock().unwrap();
        roots::add_scan_root(&conn, &root_dir.to_string_lossy(), None).unwrap();

        assert!(validate_reveal_path(&conn, &allowed_file.to_string_lossy()).is_ok());
        assert!(matches!(
            validate_reveal_path(&conn, &outside_file.to_string_lossy()),
            Err(AppError::PermissionDenied(_))
        ));

        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn reveal_explorer_raw_arg_quotes_only_path_for_spaces_and_commas() {
        let arg = format_explorer_select_raw_arg(r"E:\8-3\8-3-2018\Anh 20, final.jpg");
        assert_eq!(arg, r#"/select,"E:\8-3\8-3-2018\Anh 20, final.jpg""#);
    }

    #[test]
    fn reextract_photo_metadata_persists_dimensions_and_metadata_json() {
        let n = SEC_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "picturescan_reextract_{}_{}",
            std::process::id(),
            n
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let img_path = dir.join("sample.png");
        let img = image::RgbImage::from_fn(24, 16, |x, y| {
            image::Rgb([(x * 10) as u8, (y * 15) as u8, 128])
        });
        img.save(&img_path).unwrap();

        let database = db::open(&dir.join("test.db")).unwrap();
        let conn = database.conn.lock().unwrap();
        let root = roots::add_scan_root(&conn, &dir.to_string_lossy(), None).unwrap();
        conn.execute(
            "INSERT INTO folders (root_id, path, path_key, name) VALUES (?1, ?2, ?3, 'root')",
            rusqlite::params![
                root.id,
                dir.to_string_lossy().to_string(),
                roots::path_comparison_key(&dir.to_string_lossy()),
            ],
        )
        .unwrap();
        let folder_id = conn.last_insert_rowid();
        let path_str = img_path.to_string_lossy().to_string();
        conn.execute(
            "INSERT INTO photos (folder_id, path, path_key, file_name, extension, size_bytes, metadata_status, metadata_json)
             VALUES (?1, ?2, ?3, 'sample.png', 'PNG', 100, 'not_inspected', NULL)",
            rusqlite::params![folder_id, path_str, roots::path_comparison_key(&path_str)],
        )
        .unwrap();
        let photo_id = conn.last_insert_rowid();

        let res = reextract_photo_metadata_in_conn(&conn, photo_id).unwrap();
        assert_eq!(res.width, Some(24));
        assert_eq!(res.height, Some(16));
        assert_ne!(res.metadata_status, "not_inspected");

        let (db_w, db_h, db_status, db_json): (Option<i64>, Option<i64>, String, Option<String>) =
            conn.query_row(
                "SELECT width, height, metadata_status, metadata_json FROM photos WHERE id = ?1",
                rusqlite::params![photo_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(db_w, Some(24));
        assert_eq!(db_h, Some(16));
        assert_eq!(db_status, res.metadata_status);
        assert!(db_json.is_some());

        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
