//! Read-only background photo scanner engine.
//!
//! Safety invariants:
//! - Original photo files are opened strictly read-only and are never modified.
//! - Symlinks and directory junctions are never followed (`follow_links(false)`).
//! - Unvisited photos/folders are NEVER deleted when a scan is cancelled,
//!   paused, fails, or encounters an unreadable/disconnected root. Pruning
//!   happens per-root and ONLY after that root completes traversal cleanly.

use crate::error::AppError;
use crate::roots::{
    PathRelation, ScanRoot, compare_paths, normalize_path_str, path_comparison_key,
};
use crate::thumbnails::{
    PhotoMetadata, extract_photo_metadata, extract_photo_metadata_cancellable,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Instant, UNIX_EPOCH};
use walkdir::WalkDir;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScanMode {
    Initial,
    Incremental,
    Quick,
    Deep,
}

impl ScanMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            ScanMode::Initial => "initial",
            ScanMode::Incremental => "incremental",
            ScanMode::Quick => "quick",
            ScanMode::Deep => "deep",
        }
    }

    pub fn display_label(&self) -> &'static str {
        match self {
            ScanMode::Initial => "Initial",
            ScanMode::Incremental => "Incremental",
            ScanMode::Quick => "Quick",
            ScanMode::Deep => "Deep",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ScanScope {
    #[default]
    FullRoot,
    /// Targeted dirty paths or directories keyed by `root_id`.
    /// Never permits root-wide pruning.
    TargetedPaths(HashMap<i64, Vec<PathBuf>>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanPolicy {
    pub full_root_traversal: bool,
    pub verify_content_hash: bool,
    pub verify_metadata: bool,
    pub reconcile_missing: bool,
}

impl ScanPolicy {
    pub fn for_mode_and_scope(mode: ScanMode, is_full_root: bool) -> Self {
        match mode {
            ScanMode::Initial => Self {
                full_root_traversal: true,
                verify_content_hash: false,
                verify_metadata: false,
                reconcile_missing: true,
            },
            ScanMode::Incremental | ScanMode::Quick => Self {
                full_root_traversal: is_full_root,
                verify_content_hash: false,
                verify_metadata: false,
                reconcile_missing: is_full_root,
            },
            ScanMode::Deep => Self {
                full_root_traversal: true,
                verify_content_hash: true,
                verify_metadata: true,
                reconcile_missing: true,
            },
        }
    }
}

pub const RAW_EXTENSIONS: &[&str] = &[
    "arw", "cr2", "cr3", "nef", "nrw", "raf", "dng", "srf", "sr2", "orf", "rw2", "pef",
];

pub const HEIC_EXTENSIONS: &[&str] = &["heic", "heif"];

pub const SUPPORTED_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "heic", "heif", "avif", "png", "webp", "bmp", "gif", "tiff", "tif", "arw",
    "cr2", "cr3", "nef", "nrw", "raf", "dng", "srf", "sr2", "orf", "rw2", "pef",
];

pub fn is_raw_extension(ext: &str) -> bool {
    let lower = ext.to_ascii_lowercase();
    RAW_EXTENSIONS.iter().any(|s| *s == lower)
}

pub fn is_heic_extension(ext: &str) -> bool {
    let lower = ext.to_ascii_lowercase();
    HEIC_EXTENSIONS.iter().any(|s| *s == lower)
}

pub const DEFAULT_EXCLUDED_DIRS: &[&str] = &[
    // Windows system & trash folders
    "system volume information",
    "$recycle.bin",
    "windows",
    "program files",
    "program files (x86)",
    "programdata",
    "recovery",
    // macOS & Linux system / trash / cache folders
    ".trash",
    ".trashes",
    ".spotlight-v100",
    ".fseventsd",
    ".documentrevisions-v100",
    "lost+found",
    ".cache",
    // Developer folders
    "node_modules",
    ".git",
];

const BATCH_SIZE: usize = 250;
const MAX_FOLDER_CACHE_ENTRIES: usize = 4_096;
const MAX_HASH_WORKERS: usize = 4;

pub fn is_supported_photo_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| {
            let lower = ext.to_ascii_lowercase();
            SUPPORTED_EXTENSIONS.iter().any(|s| *s == lower)
        })
        .unwrap_or(false)
}

pub fn is_excluded_dir_name(name: &str, custom_exclusions: &[String]) -> bool {
    let lower = name.to_ascii_lowercase();
    if DEFAULT_EXCLUDED_DIRS.iter().any(|d| *d == lower) {
        return true;
    }
    custom_exclusions
        .iter()
        .any(|c| c.trim().eq_ignore_ascii_case(name))
}

enum HashReadOutcome {
    Hashed(String),
    Cancelled,
    NotFound,
    IoError(std::io::Error),
}

fn hash_file_readonly_cancellable(path: &Path, cancelled: &AtomicBool) -> HashReadOutcome {
    if cancelled.load(Ordering::Relaxed) {
        return HashReadOutcome::Cancelled;
    }
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return HashReadOutcome::NotFound,
        Err(e) => return HashReadOutcome::IoError(e),
    };
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut hasher = blake3::Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    let mut chunks: u32 = 0;
    loop {
        if chunks.is_multiple_of(4) && cancelled.load(Ordering::Relaxed) {
            return HashReadOutcome::Cancelled;
        }
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                hasher.update(&buf[..n]);
                chunks = chunks.wrapping_add(1);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return HashReadOutcome::NotFound;
            }
            Err(e) => return HashReadOutcome::IoError(e),
        }
    }
    if cancelled.load(Ordering::Relaxed) {
        return HashReadOutcome::Cancelled;
    }
    HashReadOutcome::Hashed(hasher.finalize().to_hex().to_string())
}

pub fn hash_file_readonly(path: &Path) -> Result<String, std::io::Error> {
    let never_cancelled = AtomicBool::new(false);
    match hash_file_readonly_cancellable(path, &never_cancelled) {
        HashReadOutcome::Hashed(h) => Ok(h),
        HashReadOutcome::NotFound => Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "file not found",
        )),
        HashReadOutcome::IoError(e) => Err(e),
        HashReadOutcome::Cancelled => Err(std::io::Error::new(
            std::io::ErrorKind::Interrupted,
            "hashing cancelled",
        )),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TraversalCompleteness {
    Complete,
    Partial,
    Cancelled,
    Failed,
}

fn is_root_accessible(path: &Path) -> bool {
    path.is_dir() && std::fs::read_dir(path).is_ok()
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ScanStatusSnapshot {
    pub state: String, // "not-started" | "preparing" | "scanning" | "paused" | "completed" | "interrupted" | "failed"
    pub scan_mode: String, // "initial" | "incremental" | "quick" | "deep"
    pub session_id: Option<i64>,
    pub progress_percent: Option<u8>,
    pub phase_index: i32,
    pub current_path: Option<String>,
    pub items_inspected: u64,
    pub photos_indexed: u64,
    pub images_inserted: u64,
    pub images_updated: u64,
    pub images_missing: u64,
    pub unchanged_skipped: u64,
    pub files_verified: u64,
    pub files_rehashed: u64,
    pub metadata_updated: u64,
    pub reconciliation_state: String, // "pending" | "running" | "completed" | "skipped"
    pub folders_visited: u64,
    pub directories_skipped: u64,
    pub error_count: u64,
    pub elapsed_sec: u64,
    pub error: Option<String>,
}

impl Default for ScanStatusSnapshot {
    fn default() -> Self {
        Self {
            state: "not-started".into(),
            scan_mode: "incremental".into(),
            session_id: None,
            progress_percent: Some(0),
            phase_index: -1,
            current_path: None,
            items_inspected: 0,
            photos_indexed: 0,
            images_inserted: 0,
            images_updated: 0,
            images_missing: 0,
            unchanged_skipped: 0,
            files_verified: 0,
            files_rehashed: 0,
            metadata_updated: 0,
            reconciliation_state: "pending".into(),
            folders_visited: 0,
            directories_skipped: 0,
            error_count: 0,
            elapsed_sec: 0,
            error: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanLogEvent {
    pub id: String,
    pub severity: String, // "info" | "warning" | "error"
    pub title: String,
    pub path: Option<String>,
    pub detail: String,
}

pub trait ScanEventSink: Send + Sync {
    fn emit_progress(&self, snapshot: &ScanStatusSnapshot);
    fn emit_log(&self, entry: &ScanLogEvent);
    fn emit_finished(&self, snapshot: &ScanStatusSnapshot);
}

#[cfg(test)]
#[derive(Default)]
pub struct NoopEventSink;

#[cfg(test)]
impl ScanEventSink for NoopEventSink {
    fn emit_progress(&self, _snapshot: &ScanStatusSnapshot) {}
    fn emit_log(&self, _entry: &ScanLogEvent) {}
    fn emit_finished(&self, _snapshot: &ScanStatusSnapshot) {}
}

struct PauseGate {
    paused: Mutex<bool>,
    cvar: Condvar,
}

impl PauseGate {
    fn new() -> Self {
        Self {
            paused: Mutex::new(false),
            cvar: Condvar::new(),
        }
    }

    fn set_paused(&self, val: bool) {
        let mut guard = self
            .paused
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = val;
        if !val {
            self.cvar.notify_all();
        }
    }

    fn wait_while_paused(&self, cancelled: &AtomicBool) {
        let mut guard = self
            .paused
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while *guard && !cancelled.load(Ordering::SeqCst) {
            guard = self
                .cvar
                .wait(guard)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }
}

pub struct ScanCoordinator {
    running: AtomicBool,
    cancelled: AtomicBool,
    pause_gate: PauseGate,
    status: Mutex<ScanStatusSnapshot>,
}

impl ScanCoordinator {
    pub fn new() -> Self {
        Self {
            running: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
            pause_gate: PauseGate::new(),
            status: Mutex::new(ScanStatusSnapshot::default()),
        }
    }

    pub fn try_acquire(&self) -> Result<(), AppError> {
        if self
            .running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(AppError::ScanAlreadyRunning(
                "A scan session is already in progress.".into(),
            ));
        }
        self.cancelled.store(false, Ordering::SeqCst);
        self.pause_gate.set_paused(false);
        Ok(())
    }

    pub fn release(&self) {
        self.pause_gate.set_paused(false);
        self.running.store(false, Ordering::SeqCst);
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub fn pause(&self) -> Result<ScanStatusSnapshot, AppError> {
        if !self.is_running() {
            return Ok(self.snapshot());
        }
        self.pause_gate.set_paused(true);
        let mut st = self
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if st.state == "scanning" || st.state == "preparing" {
            st.state = "paused".into();
        }
        Ok(st.clone())
    }

    pub fn resume(&self) -> Result<ScanStatusSnapshot, AppError> {
        if !self.is_running() {
            return Ok(self.snapshot());
        }
        let mut st = self
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if st.state == "paused" {
            st.state = "scanning".into();
        }
        let snap = st.clone();
        drop(st);
        self.pause_gate.set_paused(false);
        Ok(snap)
    }

    pub fn cancel(&self) -> Result<ScanStatusSnapshot, AppError> {
        if !self.is_running() {
            return Ok(self.snapshot());
        }
        self.cancelled.store(true, Ordering::SeqCst);
        self.pause_gate.set_paused(false);
        Ok(self.snapshot())
    }

    pub fn snapshot(&self) -> ScanStatusSnapshot {
        self.status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn update_status<F: FnOnce(&mut ScanStatusSnapshot)>(&self, f: F) -> ScanStatusSnapshot {
        let mut st = self
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        f(&mut st);
        st.clone()
    }

    fn check_pause_and_cancel(&self) -> bool {
        self.pause_gate.wait_while_paused(&self.cancelled);
        self.cancelled.load(Ordering::SeqCst)
    }
}

struct RootTarget {
    id: i64,
    path: String,
    label: String,
}

struct PendingPhoto {
    folder_path: String,
    photo_path: String,
    file_name: String,
    extension: String,
    size_bytes: i64,
    modified_at: i64,
}

fn load_enabled_roots(
    conn: &Connection,
    root_ids: Option<&[i64]>,
) -> Result<Vec<RootTarget>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT id, path, COALESCE(label, path) FROM scan_roots WHERE enabled = 1 ORDER BY id ASC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(RootTarget {
            id: r.get(0)?,
            path: r.get(1)?,
            label: r.get(2)?,
        })
    })?;

    let mut targets = Vec::new();
    for row in rows {
        let r = row?;
        if let Some(filter_ids) = root_ids
            && !filter_ids.contains(&r.id)
        {
            continue;
        }
        targets.push(r);
    }
    Ok(deduplicate_overlapping_roots(targets))
}

/// Remove redundant overlapping/nested scan roots so the same directory subtree
/// is never walked or counted twice in a single scan session.
fn deduplicate_overlapping_roots(targets: Vec<RootTarget>) -> Vec<RootTarget> {
    if targets.len() <= 1 {
        return targets;
    }
    let normalized: Vec<String> = targets
        .iter()
        .map(|t| normalize_path_str(&t.path).unwrap_or_else(|_| t.path.clone()))
        .collect();

    let mut kept = Vec::with_capacity(targets.len());
    for (i, target) in targets.into_iter().enumerate() {
        let is_redundant = normalized.iter().enumerate().any(|(j, other_path)| {
            if i == j {
                return false;
            }
            match compare_paths(&normalized[i], other_path) {
                PathRelation::ChildOf => true,
                PathRelation::Equal => j < i,
                PathRelation::ParentOf | PathRelation::Disjoint => false,
            }
        });
        if !is_redundant {
            kept.push(target);
        }
    }
    kept
}

fn record_activity(
    conn: &Connection,
    session_id: i64,
    kind: &str,
    message: &str,
    source: Option<&str>,
    status: &str,
) {
    let _ = conn.execute(
        "INSERT INTO activity_events (session_id, kind, message, source, status)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![session_id, kind, message, source, status],
    );
}

fn ensure_folder_row(
    tx: &Connection,
    root_id: i64,
    root_path: &str,
    folder_path: &str,
    session_id: i64,
    cache: &mut HashMap<String, i64>,
) -> Result<i64, AppError> {
    if let Some(&id) = cache.get(folder_path) {
        return Ok(id);
    }

    let folder_key = path_comparison_key(folder_path);
    let root_key = path_comparison_key(root_path);
    let parent_id = if folder_key == root_key {
        None
    } else if let Some(parent) = Path::new(folder_path).parent() {
        let parent_norm = normalize_path_str(&parent.to_string_lossy())?;
        let parent_key = path_comparison_key(&parent_norm);
        if parent_key.len() >= root_key.len() && parent_key != folder_key {
            Some(ensure_folder_row(
                tx,
                root_id,
                root_path,
                &parent_norm,
                session_id,
                cache,
            )?)
        } else {
            None
        }
    } else {
        None
    };

    let name = Path::new(folder_path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| folder_path.to_string());

    let path_key = path_comparison_key(folder_path);
    {
        let mut upsert_stmt = tx.prepare_cached(
            "INSERT INTO folders (root_id, parent_id, path, path_key, name, skipped, skip_reason, scanned_at, last_seen_session_id)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, NULL, unixepoch(), ?6)
             ON CONFLICT(path_key) DO UPDATE SET
                parent_id = excluded.parent_id,
                path = excluded.path,
                name = excluded.name,
                skipped = 0,
                skip_reason = NULL,
                scanned_at = unixepoch(),
                last_seen_session_id = excluded.last_seen_session_id",
        )?;
        upsert_stmt.execute(params![
            root_id,
            parent_id,
            folder_path,
            path_key,
            name,
            session_id
        ])?;
    }

    let id: i64 = {
        let mut id_stmt = tx.prepare_cached("SELECT id FROM folders WHERE path_key = ?1")?;
        id_stmt.query_row(params![path_key], |r| r.get(0))?
    };
    if cache.len() >= MAX_FOLDER_CACHE_ENTRIES {
        cache.clear();
    }
    cache.insert(folder_path.to_string(), id);
    Ok(id)
}

struct BatchCounts {
    written: u64,
    inserted: u64,
    updated: u64,
    content_updated: u64,
    unchanged_skipped: u64,
    files_verified: u64,
    files_rehashed: u64,
    metadata_updated: u64,
    hash_errors: u64,
    protected_paths: Vec<String>,
    io_errors: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
struct ExistingPhotoRecord {
    id: i64,
    path: String,
    size_bytes: i64,
    modified_at: Option<i64>,
    content_hash: Option<String>,
    width: Option<i64>,
    height: Option<i64>,
    taken_at: Option<i64>,
    camera: Option<String>,
    lens: Option<String>,
    editing_software: Option<String>,
    metadata_status: String,
    hdr_status: String,
    metadata_json: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ResolvedMetadata {
    width: Option<i64>,
    height: Option<i64>,
    taken_at: Option<i64>,
    camera: Option<String>,
    lens: Option<String>,
    editing_software: Option<String>,
    metadata_status: String,
    hdr_status: String,
    metadata_json: Option<String>,
}

/// Resolve extracted metadata against an existing DB record while distinguishing:
/// - Authoritative presence (`Some(v)` -> sets `Some(v)`)
/// - Authoritative absence (`authoritative == true && None` -> clears stale value to `None`)
/// - Extraction failure / unsupported format (`authoritative == false` -> preserves existing)
fn resolve_metadata(
    existing: Option<&ExistingPhotoRecord>,
    extracted: &PhotoMetadata,
) -> ResolvedMetadata {
    let extraction_failed = extracted.metadata_status == "failed";
    let width = if extracted.width.is_some() {
        extracted.width
    } else if extracted.dimensions_authoritative && !extraction_failed {
        None
    } else {
        existing.and_then(|e| e.width)
    };
    let height = if extracted.height.is_some() {
        extracted.height
    } else if extracted.dimensions_authoritative && !extraction_failed {
        None
    } else {
        existing.and_then(|e| e.height)
    };

    let (taken_at, camera, lens, editing_software) =
        if extracted.exif_authoritative && !extraction_failed {
            (
                extracted.taken_at,
                extracted.camera.clone(),
                extracted.lens.clone(),
                extracted.editing_software.clone(),
            )
        } else {
            (
                extracted
                    .taken_at
                    .or_else(|| existing.and_then(|e| e.taken_at)),
                extracted
                    .camera
                    .clone()
                    .or_else(|| existing.and_then(|e| e.camera.clone())),
                extracted
                    .lens
                    .clone()
                    .or_else(|| existing.and_then(|e| e.lens.clone())),
                extracted
                    .editing_software
                    .clone()
                    .or_else(|| existing.and_then(|e| e.editing_software.clone())),
            )
        };

    let (metadata_status, hdr_status, metadata_json) = if extraction_failed {
        // Never overwrite valid existing rich metadata on an extraction failure
        match existing {
            Some(ex) if ex.metadata_json.is_some() => (
                ex.metadata_status.clone(),
                ex.hdr_status.clone(),
                ex.metadata_json.clone(),
            ),
            _ => (
                extracted.metadata_status.clone(),
                extracted.hdr_status.clone(),
                extracted.metadata_json.clone(),
            ),
        }
    } else {
        (
            extracted.metadata_status.clone(),
            extracted.hdr_status.clone(),
            extracted.metadata_json.clone(),
        )
    };

    ResolvedMetadata {
        width,
        height,
        taken_at,
        camera,
        lens,
        editing_software,
        metadata_status,
        hdr_status,
        metadata_json,
    }
}

enum PreparedItem {
    /// Unchanged file already in DB with matching content/metadata.
    /// Only needs `last_seen_session_id` touched (avoids FTS5 trigger & thumbnail churn).
    Unchanged {
        photo_id: i64,
        verified: bool,
        rehashed: bool,
    },
    /// New or modified file whose content hash and resolved metadata must be upserted.
    Upsert {
        is_new: bool,
        content_hash: String,
        meta: ResolvedMetadata,
        verified: bool,
        rehashed: bool,
        content_changed: bool,
        metadata_changed: bool,
    },
}

fn compute_worker_count(work_len: usize) -> usize {
    if work_len <= 4 {
        return 1;
    }
    let cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2);
    cpus.clamp(1, MAX_HASH_WORKERS).min(work_len)
}

#[allow(clippy::too_many_arguments)]
fn flush_photo_batch(
    conn: &mut Connection,
    coordinator: &ScanCoordinator,
    policy: ScanPolicy,
    root_id: i64,
    root_path: &str,
    session_id: i64,
    batch: &mut Vec<PendingPhoto>,
    folder_cache: &mut HashMap<String, i64>,
) -> Result<BatchCounts, AppError> {
    if batch.is_empty() {
        return Ok(BatchCounts {
            written: 0,
            inserted: 0,
            updated: 0,
            content_updated: 0,
            unchanged_skipped: 0,
            files_verified: 0,
            files_rehashed: 0,
            metadata_updated: 0,
            hash_errors: 0,
            protected_paths: Vec::new(),
            io_errors: Vec::new(),
        });
    }

    // Phase 1: Look up existing rows using a cached prepared statement.
    // In Quick/Incremental/Initial mode, unchanged (path, size, mtime, non-empty hash)
    // files skip BLAKE3 hashing, EXIF parsing, and FTS5 update triggers.
    // In Deep mode (`verify_content_hash` / `verify_metadata`), existing rows are
    // verified in Phase 2 and downgraded to `Unchanged` if content & metadata still match.
    let mut prepared: Vec<Option<PreparedItem>> = (0..batch.len()).map(|_| None).collect();
    let mut work_items: Vec<(usize, Option<ExistingPhotoRecord>)> = Vec::new();

    {
        let mut lookup_stmt = conn.prepare_cached(
            "SELECT id, path, size_bytes, modified_at, content_hash, width, height, taken_at, camera, lens, editing_software, metadata_status, COALESCE(hdr_status, 'unknown'), metadata_json
             FROM photos WHERE path_key = ?1",
        )?;
        for (idx, item) in batch.iter().enumerate() {
            if coordinator.check_pause_and_cancel() {
                break;
            }
            let p_key = path_comparison_key(&item.photo_path);
            let existing: Option<ExistingPhotoRecord> = lookup_stmt
                .query_row(params![p_key], |r| {
                    Ok(ExistingPhotoRecord {
                        id: r.get(0)?,
                        path: r.get(1)?,
                        size_bytes: r.get(2)?,
                        modified_at: r.get(3)?,
                        content_hash: r.get(4)?,
                        width: r.get(5)?,
                        height: r.get(6)?,
                        taken_at: r.get(7)?,
                        camera: r.get(8)?,
                        lens: r.get(9)?,
                        editing_software: r.get(10)?,
                        metadata_status: r.get(11)?,
                        hdr_status: r.get(12)?,
                        metadata_json: r.get(13)?,
                    })
                })
                .optional()?;

            match existing {
                Some(ex)
                    if !policy.verify_content_hash
                        && !policy.verify_metadata
                        && ex.path == item.photo_path
                        && ex.size_bytes == item.size_bytes
                        && ex.modified_at == Some(item.modified_at)
                        && ex.content_hash.as_deref().is_some_and(|h| !h.is_empty()) =>
                {
                    prepared[idx] = Some(PreparedItem::Unchanged {
                        photo_id: ex.id,
                        verified: false,
                        rehashed: false,
                    });
                }
                existing_opt => {
                    work_items.push((idx, existing_opt));
                }
            }
        }
    }

    // Phase 2: Compute BLAKE3 content hash & EXIF metadata using bounded concurrency
    // (at most MAX_HASH_WORKERS threads / open files), checking pause/cancel before
    // and during each file without holding any SQLite lock.
    let hash_errors = AtomicU64::new(0);
    let mut protected_paths: Vec<String> = Vec::new();
    let mut io_errors: Vec<(String, String)> = Vec::new();

    let evaluate_item = |item: &PendingPhoto,
                         existing: Option<&ExistingPhotoRecord>,
                         computed_hash: String,
                         extracted: PhotoMetadata|
     -> PreparedItem {
        let resolved = resolve_metadata(existing, &extracted);
        match existing {
            Some(ex) => {
                let metadata_unchanged = ex.width == resolved.width
                    && ex.height == resolved.height
                    && ex.taken_at == resolved.taken_at
                    && ex.camera == resolved.camera
                    && ex.lens == resolved.lens
                    && ex.editing_software == resolved.editing_software
                    && ex.metadata_status == resolved.metadata_status
                    && ex.hdr_status == resolved.hdr_status
                    && ex.metadata_json == resolved.metadata_json;
                let hash_unchanged = ex.content_hash.as_deref() == Some(computed_hash.as_str());
                let fs_unchanged = ex.path == item.photo_path
                    && ex.size_bytes == item.size_bytes
                    && ex.modified_at == Some(item.modified_at);

                if fs_unchanged && hash_unchanged && metadata_unchanged {
                    // Deep Scan verified that content and metadata are identical:
                    // touch only `last_seen_session_id` to avoid FTS5/thumbnail churn.
                    PreparedItem::Unchanged {
                        photo_id: ex.id,
                        verified: policy.verify_content_hash || policy.verify_metadata,
                        rehashed: policy.verify_content_hash,
                    }
                } else {
                    PreparedItem::Upsert {
                        is_new: false,
                        content_hash: computed_hash,
                        meta: resolved,
                        verified: policy.verify_content_hash || policy.verify_metadata,
                        rehashed: policy.verify_content_hash,
                        content_changed: !hash_unchanged,
                        metadata_changed: !metadata_unchanged,
                    }
                }
            }
            None => PreparedItem::Upsert {
                is_new: true,
                content_hash: computed_hash,
                meta: resolved,
                verified: false,
                rehashed: false,
                content_changed: true,
                metadata_changed: false,
            },
        }
    };

    if !work_items.is_empty() && !coordinator.is_cancelled() {
        let worker_count = compute_worker_count(work_items.len());
        if worker_count == 1 {
            for (idx, existing_opt) in &work_items {
                if coordinator.check_pause_and_cancel() {
                    break;
                }
                let item = &batch[*idx];
                let p = Path::new(&item.photo_path);
                match hash_file_readonly_cancellable(p, &coordinator.cancelled) {
                    HashReadOutcome::Hashed(h) => {
                        let extracted =
                            extract_photo_metadata_cancellable(p, Some(&coordinator.cancelled));
                        prepared[*idx] =
                            Some(evaluate_item(item, existing_opt.as_ref(), h, extracted));
                    }
                    HashReadOutcome::Cancelled => break,
                    HashReadOutcome::NotFound => {}
                    HashReadOutcome::IoError(err) => {
                        hash_errors.fetch_add(1, Ordering::Relaxed);
                        protected_paths.push(path_comparison_key(&item.photo_path));
                        io_errors.push((item.photo_path.clone(), err.to_string()));
                    }
                }
            }
        } else {
            let next_work = std::sync::atomic::AtomicUsize::new(0);
            let results: Mutex<Vec<(usize, PreparedItem)>> =
                Mutex::new(Vec::with_capacity(work_items.len()));
            let worker_io_errs: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
            let batch_ref: &[PendingPhoto] = batch.as_slice();
            let work_ref: &[(usize, Option<ExistingPhotoRecord>)] = work_items.as_slice();
            let hash_err_ref = &hash_errors;

            std::thread::scope(|scope| {
                for _ in 0..worker_count {
                    scope.spawn(|| {
                        let mut local = Vec::new();
                        let mut local_errs = Vec::new();
                        loop {
                            if coordinator.check_pause_and_cancel() {
                                break;
                            }
                            let pos = next_work.fetch_add(1, Ordering::Relaxed);
                            if pos >= work_ref.len() {
                                break;
                            }
                            let (idx, ref existing_opt) = work_ref[pos];
                            let item = &batch_ref[idx];
                            let p = Path::new(&item.photo_path);
                            match hash_file_readonly_cancellable(p, &coordinator.cancelled) {
                                HashReadOutcome::Hashed(h) => {
                                    let extracted = extract_photo_metadata_cancellable(
                                        p,
                                        Some(&coordinator.cancelled),
                                    );
                                    local.push((
                                        idx,
                                        evaluate_item(item, existing_opt.as_ref(), h, extracted),
                                    ));
                                }
                                HashReadOutcome::Cancelled => break,
                                HashReadOutcome::NotFound => {}
                                HashReadOutcome::IoError(err) => {
                                    hash_err_ref.fetch_add(1, Ordering::Relaxed);
                                    local_errs.push((item.photo_path.clone(), err.to_string()));
                                }
                            }
                        }
                        if !local.is_empty() {
                            let mut guard = results
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            guard.extend(local);
                        }
                        if !local_errs.is_empty() {
                            let mut guard = worker_io_errs
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            guard.extend(local_errs);
                        }
                    });
                }
            });

            for (idx, prep_item) in results.into_inner().unwrap_or_default() {
                prepared[idx] = Some(prep_item);
            }
            for (path, err_msg) in worker_io_errs.into_inner().unwrap_or_default() {
                protected_paths.push(path_comparison_key(&path));
                io_errors.push((path, err_msg));
            }
        }
    }

    // Never commit a partially prepared batch after cancellation is requested.
    if coordinator.is_cancelled() || prepared.iter().all(|p| p.is_none()) {
        batch.clear();
        return Ok(BatchCounts {
            written: 0,
            inserted: 0,
            updated: 0,
            content_updated: 0,
            unchanged_skipped: 0,
            files_verified: 0,
            files_rehashed: 0,
            metadata_updated: 0,
            hash_errors: hash_errors.load(Ordering::Relaxed),
            protected_paths,
            io_errors,
        });
    }

    // Phase 3: Single transactional batch commit with cached prepared statements.
    // Local counters are only returned after `tx.commit()` succeeds.
    let tx = conn.transaction()?;
    let mut written = 0u64;
    let mut inserted = 0u64;
    let mut updated = 0u64;
    let mut content_updated = 0u64;
    let mut unchanged_skipped = 0u64;
    let mut files_verified = 0u64;
    let mut files_rehashed = 0u64;
    let mut metadata_updated = 0u64;

    for (item, prep_opt) in batch.iter().zip(prepared) {
        let Some(prep) = prep_opt else {
            continue;
        };
        let folder_id = ensure_folder_row(
            &tx,
            root_id,
            root_path,
            &item.folder_path,
            session_id,
            folder_cache,
        )?;

        match prep {
            PreparedItem::Unchanged {
                photo_id,
                verified,
                rehashed,
            } => {
                let mut touch_stmt =
                    tx.prepare_cached("UPDATE photos SET last_seen_session_id = ?1 WHERE id = ?2")?;
                touch_stmt.execute(params![session_id, photo_id])?;
                if verified {
                    files_verified += 1;
                } else {
                    unchanged_skipped += 1;
                }
                if rehashed {
                    files_rehashed += 1;
                }
            }
            PreparedItem::Upsert {
                is_new,
                content_hash,
                meta,
                verified,
                rehashed,
                content_changed,
                metadata_changed,
            } => {
                let p_key = path_comparison_key(&item.photo_path);
                let mut upsert_stmt = tx.prepare_cached(
                    "INSERT INTO photos (
                        folder_id, path, path_key, file_name, extension, size_bytes, width, height, modified_at, taken_at, content_hash, camera, lens, editing_software, metadata_status, hdr_status, metadata_json, indexed_at, last_seen_session_id
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, unixepoch(), ?18)
                     ON CONFLICT(path_key) DO UPDATE SET
                        folder_id = excluded.folder_id,
                        path = excluded.path,
                        file_name = excluded.file_name,
                        extension = excluded.extension,
                        size_bytes = excluded.size_bytes,
                        width = excluded.width,
                        height = excluded.height,
                        modified_at = excluded.modified_at,
                        taken_at = excluded.taken_at,
                        content_hash = excluded.content_hash,
                        camera = excluded.camera,
                        lens = excluded.lens,
                        editing_software = excluded.editing_software,
                        metadata_status = excluded.metadata_status,
                        hdr_status = excluded.hdr_status,
                        metadata_json = excluded.metadata_json,
                        indexed_at = unixepoch(),
                        last_seen_session_id = excluded.last_seen_session_id",
                )?;
                upsert_stmt.execute(params![
                    folder_id,
                    item.photo_path,
                    p_key,
                    item.file_name,
                    item.extension,
                    item.size_bytes,
                    meta.width,
                    meta.height,
                    item.modified_at,
                    meta.taken_at,
                    content_hash,
                    meta.camera,
                    meta.lens,
                    meta.editing_software,
                    meta.metadata_status,
                    meta.hdr_status,
                    meta.metadata_json,
                    session_id
                ])?;
                if is_new {
                    inserted += 1;
                } else {
                    updated += 1;
                }
                if content_changed {
                    content_updated += 1;
                }
                if verified {
                    files_verified += 1;
                }
                if rehashed {
                    files_rehashed += 1;
                }
                if metadata_changed {
                    metadata_updated += 1;
                }
            }
        }
        written += 1;
    }
    tx.commit()?;
    batch.clear();
    Ok(BatchCounts {
        written,
        inserted,
        updated,
        content_updated,
        unchanged_skipped,
        files_verified,
        files_rehashed,
        metadata_updated,
        hash_errors: hash_errors.load(Ordering::Relaxed),
        protected_paths,
        io_errors,
    })
}

fn prune_stale_rows_for_completed_root(
    conn: &mut Connection,
    root_id: i64,
    session_id: i64,
) -> Result<u64, AppError> {
    let tx = conn.transaction()?;

    // DATA-003: Preserve user `favorite` flags when an unmodified photo is
    // renamed or moved within the same scan root (matching content_hash + size).
    // Drive from stale favorited rows (`idx_photos_favorite`) and update matching
    // rows by `idx_photos_hash` so this stays O(stale_favorites * log N) instead
    // of O(N^2) on large libraries.
    let stale_favorites: Vec<(String, i64)> = {
        let mut stmt = tx.prepare(
            "SELECT DISTINCT p_old.content_hash, p_old.size_bytes
             FROM photos p_old
             JOIN folders f_old ON f_old.id = p_old.folder_id
             WHERE p_old.favorite = 1
               AND f_old.root_id = ?1
               AND (p_old.last_seen_session_id IS NULL OR p_old.last_seen_session_id != ?2)
               AND p_old.content_hash IS NOT NULL
               AND p_old.content_hash != ''",
        )?;
        let rows = stmt.query_map(params![root_id, session_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    if !stale_favorites.is_empty() {
        let mut mark_fav = tx.prepare(
            "UPDATE photos
             SET favorite = 1
             WHERE content_hash = ?1
               AND size_bytes = ?2
               AND last_seen_session_id = ?3
               AND favorite = 0
               AND folder_id IN (SELECT id FROM folders WHERE root_id = ?4)",
        )?;
        for (hash, sz) in &stale_favorites {
            mark_fav.execute(params![hash, sz, session_id, root_id])?;
        }
    }

    let deleted = tx.execute(
        "DELETE FROM photos
         WHERE folder_id IN (SELECT id FROM folders WHERE root_id = ?1)
           AND (last_seen_session_id IS NULL OR last_seen_session_id != ?2)",
        params![root_id, session_id],
    )?;
    tx.execute(
        "DELETE FROM folders
         WHERE root_id = ?1
           AND (last_seen_session_id IS NULL OR last_seen_session_id != ?2)",
        params![root_id, session_id],
    )?;
    let missing_count = deleted as u64;

    // Refresh cached photo_count on remaining folders in this root
    tx.execute(
        "UPDATE folders
         SET photo_count = (SELECT COUNT(*) FROM photos WHERE photos.folder_id = folders.id)
         WHERE root_id = ?1",
        params![root_id],
    )?;

    tx.commit()?;
    Ok(missing_count)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DropImportResult {
    pub added_roots: Vec<ScanRoot>,
    pub already_monitored_roots: Vec<i64>,
    pub indexed_photos: u64,
    pub unsupported_count: u64,
    pub first_photo_id: Option<i64>,
    pub first_root_id: Option<i64>,
    pub warnings: Vec<String>,
}

/// Import OS-dropped folders and/or individual supported image files in strict
/// read-only mode (original files are never modified, renamed, moved, or deleted).
///
/// - Dropped directories are registered as monitored `scan_roots` (or queued for
///   incremental sync if already covered by an existing root).
/// - Dropped supported image files are indexed immediately with BLAKE3 content
///   hashing and EXIF metadata extraction so they appear in Photo Library right away.
pub fn import_dropped_paths(
    conn: &mut Connection,
    raw_paths: &[String],
) -> Result<DropImportResult, AppError> {
    let mut result = DropImportResult {
        added_roots: Vec::new(),
        already_monitored_roots: Vec::new(),
        indexed_photos: 0,
        unsupported_count: 0,
        first_photo_id: None,
        first_root_id: None,
        warnings: Vec::new(),
    };

    if raw_paths.is_empty() {
        return Ok(result);
    }

    let mut folder_paths: Vec<String> = Vec::new();
    let mut image_paths: Vec<PathBuf> = Vec::new();
    let mut seen_keys = std::collections::HashSet::new();

    for raw in raw_paths {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let p = Path::new(trimmed);
        let Ok(meta) = std::fs::metadata(p) else {
            result
                .warnings
                .push(format!("Could not access dropped path: {}", trimmed));
            continue;
        };
        let canonical = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let Ok(norm) = normalize_path_str(&canonical.to_string_lossy()) else {
            continue;
        };
        let key = path_comparison_key(&norm);
        if !seen_keys.insert(key) {
            continue;
        }

        if meta.is_dir() {
            folder_paths.push(norm);
        } else if meta.is_file() {
            if is_supported_photo_extension(&canonical) {
                image_paths.push(PathBuf::from(norm));
            } else {
                result.unsupported_count += 1;
            }
        }
    }

    // 1. Register dropped directories as scan roots (or match existing owning roots)
    for dir_path in &folder_paths {
        let existing_roots: Vec<(i64, String)> = {
            let mut stmt = conn.prepare("SELECT id, path FROM scan_roots ORDER BY id ASC")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };

        let mut matched_existing: Option<i64> = None;
        let mut parent_conflict: Option<String> = None;
        for (rid, rpath) in &existing_roots {
            match compare_paths(dir_path, rpath) {
                PathRelation::Equal | PathRelation::ChildOf => {
                    matched_existing = Some(*rid);
                    break;
                }
                PathRelation::ParentOf => {
                    parent_conflict = Some(rpath.clone());
                    break;
                }
                PathRelation::Disjoint => {}
            }
        }

        if let Some(existing_id) = matched_existing {
            if !result.already_monitored_roots.contains(&existing_id) {
                result.already_monitored_roots.push(existing_id);
            }
            if result.first_root_id.is_none() {
                result.first_root_id = Some(existing_id);
            }
            continue;
        }

        if let Some(sub_path) = parent_conflict {
            result.warnings.push(format!(
                "Folder '{}' contains existing monitored subfolder '{}'. Remove the subfolder first to monitor the parent.",
                dir_path, sub_path
            ));
            continue;
        }

        match crate::roots::add_scan_root(conn, dir_path, None) {
            Ok(root) => {
                if result.first_root_id.is_none() {
                    result.first_root_id = Some(root.id);
                }
                result.added_roots.push(root);
            }
            Err(e) => {
                result.warnings.push(e.to_string());
            }
        }
    }

    // 2. Index dropped individual supported image files immediately
    if !image_paths.is_empty() {
        let mut folder_cache: HashMap<String, i64> = HashMap::new();
        let mut touched_root_ids: Vec<i64> = Vec::new();

        for img_path in &image_paths {
            let Ok(norm_photo) = normalize_path_str(&img_path.to_string_lossy()) else {
                continue;
            };
            let Some(parent) = img_path.parent() else {
                continue;
            };
            let Ok(folder_path) = normalize_path_str(&parent.to_string_lossy()) else {
                continue;
            };
            let Ok(meta) = std::fs::metadata(img_path) else {
                result
                    .warnings
                    .push(format!("Could not read metadata for '{}'", norm_photo));
                continue;
            };

            // Find existing owning scan_root or register parent folder without crawling unrelated siblings
            let (root_id, root_path) = {
                let existing_roots: Vec<(i64, String)> = {
                    let mut stmt =
                        conn.prepare("SELECT id, path FROM scan_roots ORDER BY id ASC")?;
                    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
                    rows.collect::<Result<Vec<_>, _>>()?
                };

                let owner = existing_roots.iter().find(|(_, rpath)| {
                    matches!(
                        compare_paths(&folder_path, rpath),
                        PathRelation::Equal | PathRelation::ChildOf
                    )
                });

                if let Some((rid, rpath)) = owner {
                    (*rid, rpath.clone())
                } else {
                    let label = Path::new(&folder_path)
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| folder_path.clone());
                    let root_key = path_comparison_key(&folder_path);
                    conn.execute(
                        "INSERT INTO scan_roots (path, path_key, label, root_type, enabled, initial_scan_status, last_synced_at)
                         VALUES (?1, ?2, ?3, 'folder', 1, 'partial', unixepoch())",
                        params![folder_path, root_key, label],
                    )?;
                    let new_id = conn.last_insert_rowid();
                    (new_id, folder_path.clone())
                }
            };

            let file_name = img_path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let extension = img_path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            let modified_at = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let size_bytes = meta.len() as i64;
            let content_hash = hash_file_readonly(img_path).ok();
            let photo_meta = extract_photo_metadata(img_path);
            let p_key = path_comparison_key(&norm_photo);

            let existing_photo: Option<ExistingPhotoRecord> = conn
                .query_row(
                    "SELECT id, path, size_bytes, modified_at, content_hash, width, height, taken_at, camera, lens, editing_software, metadata_status, COALESCE(hdr_status, 'unknown'), metadata_json
                     FROM photos WHERE path_key = ?1",
                    params![&p_key],
                    |r| {
                        Ok(ExistingPhotoRecord {
                            id: r.get(0)?,
                            path: r.get(1)?,
                            size_bytes: r.get(2)?,
                            modified_at: r.get(3)?,
                            content_hash: r.get(4)?,
                            width: r.get(5)?,
                            height: r.get(6)?,
                            taken_at: r.get(7)?,
                            camera: r.get(8)?,
                            lens: r.get(9)?,
                            editing_software: r.get(10)?,
                            metadata_status: r.get(11)?,
                            hdr_status: r.get(12)?,
                            metadata_json: r.get(13)?,
                        })
                    },
                )
                .optional()?;
            let resolved = resolve_metadata(existing_photo.as_ref(), &photo_meta);

            let tx = conn.transaction()?;
            // Create a synthetic session ID (NULL) for direct single-file drop
            let folder_id = {
                let f_key = path_comparison_key(&folder_path);
                if let Some(&cached) = folder_cache.get(&folder_path) {
                    cached
                } else {
                    let parent_id =
                        if path_comparison_key(&folder_path) == path_comparison_key(&root_path) {
                            None
                        } else if let Some(p_dir) = Path::new(&folder_path).parent() {
                            let p_norm = normalize_path_str(&p_dir.to_string_lossy())?;
                            let root_key = path_comparison_key(&root_path);
                            let p_key_dir = path_comparison_key(&p_norm);
                            if p_key_dir.len() >= root_key.len() && p_key_dir != f_key {
                                Some(ensure_folder_row_opt_session(
                                    &tx,
                                    root_id,
                                    &root_path,
                                    &p_norm,
                                    &mut folder_cache,
                                )?)
                            } else {
                                None
                            }
                        } else {
                            None
                        };
                    let f_name = Path::new(&folder_path)
                        .file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| folder_path.clone());
                    tx.execute(
                        "INSERT INTO folders (root_id, parent_id, path, path_key, name, skipped, skip_reason, scanned_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, 0, NULL, unixepoch())
                         ON CONFLICT(path_key) DO UPDATE SET
                            parent_id = excluded.parent_id,
                            path = excluded.path,
                            name = excluded.name,
                            scanned_at = unixepoch()",
                        params![root_id, parent_id, folder_path, f_key, f_name],
                    )?;
                    let fid: i64 = tx.query_row(
                        "SELECT id FROM folders WHERE path_key = ?1",
                        params![f_key],
                        |r| r.get(0),
                    )?;
                    folder_cache.insert(folder_path.clone(), fid);
                    fid
                }
            };

            tx.execute(
                "INSERT INTO photos (
                    folder_id, path, path_key, file_name, extension, size_bytes, width, height, modified_at, taken_at, content_hash, camera, lens, editing_software, metadata_status, hdr_status, metadata_json, indexed_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, unixepoch())
                 ON CONFLICT(path_key) DO UPDATE SET
                    folder_id = excluded.folder_id,
                    path = excluded.path,
                    file_name = excluded.file_name,
                    extension = excluded.extension,
                    size_bytes = excluded.size_bytes,
                    width = excluded.width,
                    height = excluded.height,
                    modified_at = excluded.modified_at,
                    taken_at = excluded.taken_at,
                    content_hash = COALESCE(excluded.content_hash, photos.content_hash),
                    camera = excluded.camera,
                    lens = excluded.lens,
                    editing_software = excluded.editing_software,
                    metadata_status = excluded.metadata_status,
                    hdr_status = excluded.hdr_status,
                    metadata_json = excluded.metadata_json,
                    indexed_at = unixepoch()",
                params![
                    folder_id,
                    norm_photo,
                    p_key,
                    file_name,
                    extension,
                    size_bytes,
                    resolved.width,
                    resolved.height,
                    modified_at,
                    resolved.taken_at,
                    content_hash,
                    resolved.camera,
                    resolved.lens,
                    resolved.editing_software,
                    resolved.metadata_status,
                    resolved.hdr_status,
                    resolved.metadata_json
                ],
            )?;

            let photo_id: i64 = tx.query_row(
                "SELECT id FROM photos WHERE path_key = ?1",
                params![p_key],
                |r| r.get(0),
            )?;
            if result.first_photo_id.is_none() {
                result.first_photo_id = Some(photo_id);
            }
            tx.commit()?;

            result.indexed_photos += 1;
            if !touched_root_ids.contains(&root_id) {
                touched_root_ids.push(root_id);
            }
        }

        for rid in touched_root_ids {
            let _ = conn.execute(
                "UPDATE folders
                 SET photo_count = (SELECT COUNT(*) FROM photos WHERE photos.folder_id = folders.id)
                 WHERE root_id = ?1",
                params![rid],
            );
        }
    }

    Ok(result)
}

fn ensure_folder_row_opt_session(
    tx: &Connection,
    root_id: i64,
    root_path: &str,
    folder_path: &str,
    cache: &mut HashMap<String, i64>,
) -> Result<i64, AppError> {
    if let Some(&id) = cache.get(folder_path) {
        return Ok(id);
    }
    let folder_key = path_comparison_key(folder_path);
    let root_key = path_comparison_key(root_path);
    let parent_id = if folder_key == root_key {
        None
    } else if let Some(parent) = Path::new(folder_path).parent() {
        let parent_norm = normalize_path_str(&parent.to_string_lossy())?;
        let parent_key = path_comparison_key(&parent_norm);
        if parent_key.len() >= root_key.len() && parent_key != folder_key {
            Some(ensure_folder_row_opt_session(
                tx,
                root_id,
                root_path,
                &parent_norm,
                cache,
            )?)
        } else {
            None
        }
    } else {
        None
    };

    let name = Path::new(folder_path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| folder_path.to_string());

    tx.execute(
        "INSERT INTO folders (root_id, parent_id, path, path_key, name, skipped, skip_reason, scanned_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 0, NULL, unixepoch())
         ON CONFLICT(path_key) DO UPDATE SET
            parent_id = excluded.parent_id,
            path = excluded.path,
            name = excluded.name,
            scanned_at = unixepoch()",
        params![root_id, parent_id, folder_path, folder_key, name],
    )?;
    let id: i64 = tx.query_row(
        "SELECT id FROM folders WHERE path_key = ?1",
        params![folder_key],
        |r| r.get(0),
    )?;
    cache.insert(folder_path.to_string(), id);
    Ok(id)
}

/// Execute a scan synchronously on the current thread (caller must have already
/// acquired `coordinator.try_acquire()`). Guarantees `coordinator.release()` on exit.
#[cfg(test)]
pub fn run_scan_blocking(
    db_path: PathBuf,
    coordinator: Arc<ScanCoordinator>,
    sink: Arc<dyn ScanEventSink>,
    root_ids: Option<Vec<i64>>,
    custom_exclusions: Vec<String>,
) -> Result<ScanStatusSnapshot, AppError> {
    run_scan_blocking_with_mode(
        db_path,
        coordinator,
        sink,
        root_ids,
        custom_exclusions,
        ScanMode::Incremental,
    )
}

#[cfg(test)]
pub fn run_scan_blocking_with_mode(
    db_path: PathBuf,
    coordinator: Arc<ScanCoordinator>,
    sink: Arc<dyn ScanEventSink>,
    root_ids: Option<Vec<i64>>,
    custom_exclusions: Vec<String>,
    scan_mode: ScanMode,
) -> Result<ScanStatusSnapshot, AppError> {
    run_scan_blocking_with_options(
        db_path,
        coordinator,
        sink,
        root_ids,
        custom_exclusions,
        scan_mode,
        None,
    )
}

pub fn run_scan_blocking_with_options(
    db_path: PathBuf,
    coordinator: Arc<ScanCoordinator>,
    sink: Arc<dyn ScanEventSink>,
    root_ids: Option<Vec<i64>>,
    custom_exclusions: Vec<String>,
    scan_mode: ScanMode,
    thumb_cache_dir: Option<PathBuf>,
) -> Result<ScanStatusSnapshot, AppError> {
    run_scan_blocking_with_scope(
        db_path,
        coordinator,
        sink,
        root_ids,
        custom_exclusions,
        scan_mode,
        ScanScope::FullRoot,
        thumb_cache_dir,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn run_scan_blocking_with_scope(
    db_path: PathBuf,
    coordinator: Arc<ScanCoordinator>,
    sink: Arc<dyn ScanEventSink>,
    root_ids: Option<Vec<i64>>,
    custom_exclusions: Vec<String>,
    scan_mode: ScanMode,
    scan_scope: ScanScope,
    thumb_cache_dir: Option<PathBuf>,
) -> Result<ScanStatusSnapshot, AppError> {
    let result = run_scan_inner(
        &db_path,
        &coordinator,
        sink.as_ref(),
        root_ids.as_deref(),
        &custom_exclusions,
        scan_mode,
        &scan_scope,
        thumb_cache_dir.as_deref(),
    );
    coordinator.release();
    result
}

fn estimate_incremental_progress(
    scan_mode: ScanMode,
    expected_photos: u64,
    processed_photos: u64,
) -> Option<u8> {
    if matches!(
        scan_mode,
        ScanMode::Incremental | ScanMode::Quick | ScanMode::Deep
    ) && expected_photos > 0
    {
        let pct = ((processed_photos.saturating_mul(99)) / expected_photos).min(99);
        Some(pct as u8)
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn run_scan_inner(
    db_path: &Path,
    coordinator: &ScanCoordinator,
    sink: &dyn ScanEventSink,
    root_ids: Option<&[i64]>,
    custom_exclusions: &[String],
    scan_mode: ScanMode,
    scan_scope: &ScanScope,
    thumb_cache_dir: Option<&Path>,
) -> Result<ScanStatusSnapshot, AppError> {
    let started = Instant::now();
    let mut conn = Connection::open(db_path)?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA foreign_keys = ON;
         PRAGMA synchronous = NORMAL;
         PRAGMA busy_timeout = 5000;",
    )?;

    let targets = load_enabled_roots(&conn, root_ids)?;
    if targets.is_empty() {
        let snap = coordinator.update_status(|s| {
            *s = ScanStatusSnapshot::default();
        });
        sink.emit_finished(&snap);
        return Err(AppError::NoScanTargets(
            "No enabled scan targets configured.".into(),
        ));
    }

    // FUNC-006: For full-root rescans (Incremental / Quick / Deep), query previously
    // indexed photo count across target roots so active progress can report a monotonic estimate.
    let expected_photos: u64 = if matches!(
        scan_mode,
        ScanMode::Incremental | ScanMode::Quick | ScanMode::Deep
    ) && matches!(scan_scope, ScanScope::FullRoot)
    {
        let mut sum = 0u64;
        for t in &targets {
            let cnt: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM photos p JOIN folders f ON f.id = p.folder_id WHERE f.root_id = ?1",
                    params![t.id],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            sum = sum.saturating_add(cnt.max(0) as u64);
        }
        sum
    } else {
        0
    };

    conn.execute(
        "INSERT INTO scan_sessions (status, scan_mode, folders_scanned, photos_found)
         VALUES ('running', ?1, 0, 0)",
        params![scan_mode.as_str()],
    )?;
    let session_id = conn.last_insert_rowid();

    let prep_snap = coordinator.update_status(|s| {
        s.state = "preparing".into();
        s.scan_mode = scan_mode.as_str().into();
        s.session_id = Some(session_id);
        s.progress_percent = None;
        s.phase_index = 0;
        s.current_path = None;
        s.items_inspected = 0;
        s.photos_indexed = 0;
        s.images_inserted = 0;
        s.images_updated = 0;
        s.images_missing = 0;
        s.unchanged_skipped = 0;
        s.files_verified = 0;
        s.files_rehashed = 0;
        s.metadata_updated = 0;
        s.reconciliation_state = "pending".into();
        s.folders_visited = 0;
        s.directories_skipped = 0;
        s.error_count = 0;
        s.elapsed_sec = 0;
        s.error = None;
    });
    sink.emit_progress(&prep_snap);

    record_activity(
        &conn,
        session_id,
        "scan_started",
        &format!(
            "{} scan started across {} location(s)",
            scan_mode.display_label(),
            targets.len()
        ),
        None,
        "info",
    );
    sink.emit_log(&ScanLogEvent {
        id: format!("start-{}", session_id),
        severity: "info".into(),
        title: match scan_mode {
            ScanMode::Initial => "Initial scan started".into(),
            ScanMode::Deep => "Deep scan started".into(),
            ScanMode::Quick => "Quick scan started".into(),
            ScanMode::Incremental => "Checking for photo changes".into(),
        },
        path: None,
        detail: format!("Scanning {} location(s) in read-only mode.", targets.len()),
    });

    let mut total_items: u64 = 0;
    let mut total_photos: u64 = 0;
    let mut total_inserted: u64 = 0;
    let mut total_updated: u64 = 0;
    let mut total_content_updated: u64 = 0;
    let mut total_missing: u64 = 0;
    let mut total_unchanged_skipped: u64 = 0;
    let mut total_files_verified: u64 = 0;
    let mut total_files_rehashed: u64 = 0;
    let mut total_metadata_updated: u64 = 0;
    let mut reconciliation_state = "pending".to_string();
    let mut total_folders: u64 = 0;
    let total_skipped_dirs = Arc::new(AtomicU64::new(0));
    let mut total_errors: u64 = 0;
    let mut any_root_failed = false;
    let mut fatal_error: Option<String> = None;
    let mut log_seq: u64 = 0;
    let mut last_emit = Instant::now();

    for root in &targets {
        if coordinator.check_pause_and_cancel() {
            break;
        }

        let _ = conn.execute(
            "UPDATE scan_roots
             SET last_sync_attempt_at = unixepoch(),
                 initial_scan_status = CASE
                     WHEN initial_scan_status IN ('pending', 'failed') THEN 'in_progress'
                     ELSE initial_scan_status
                 END
             WHERE id = ?1",
            params![root.id],
        );

        let root_path_obj = Path::new(&root.path);
        if !root_path_obj.is_dir() || std::fs::read_dir(root_path_obj).is_err() {
            any_root_failed = true;
            total_errors += 1;
            let msg = format!(
                "This drive or folder ('{}') is currently unavailable. Its indexed photos have been preserved.",
                root.path
            );
            let _ = conn.execute(
                "UPDATE scan_roots
                 SET initial_scan_status = CASE
                         WHEN initial_scan_status = 'in_progress' THEN 'failed'
                         ELSE initial_scan_status
                     END,
                     last_sync_error = ?1
                 WHERE id = ?2",
                params![msg, root.id],
            );
            record_activity(
                &conn,
                session_id,
                "root_unavailable",
                &msg,
                Some(&root.path),
                "error",
            );
            log_seq += 1;
            sink.emit_log(&ScanLogEvent {
                id: format!("err-{}-{}", session_id, log_seq),
                severity: "error".into(),
                title: format!("Unavailable location: {}", root.label),
                path: Some(root.path.clone()),
                detail: msg,
            });
            continue;
        }

        let mut folder_cache: HashMap<String, i64> = HashMap::new();
        let mut batch: Vec<PendingPhoto> = Vec::with_capacity(BATCH_SIZE);
        let mut inaccessible_prefixes: Vec<String> = Vec::new();
        let mut root_had_fatal_error = false;
        let mut root_cancelled = false;

        let targeted_for_root: Option<&[PathBuf]> = match scan_scope {
            ScanScope::FullRoot => None,
            ScanScope::TargetedPaths(map)
                if !matches!(scan_mode, ScanMode::Initial | ScanMode::Deep) =>
            {
                map.get(&root.id)
                    .map(Vec::as_slice)
                    .filter(|s| !s.is_empty())
            }
            ScanScope::TargetedPaths(_) => None,
        };
        let policy = ScanPolicy::for_mode_and_scope(scan_mode, targeted_for_root.is_none());

        // Ensure the root directory itself is recorded
        {
            let tx = conn.transaction()?;
            if let Err(e) = ensure_folder_row(
                &tx,
                root.id,
                &root.path,
                &root.path,
                session_id,
                &mut folder_cache,
            ) {
                fatal_error = Some(e.to_string());
                any_root_failed = true;
                total_errors += 1;
                break;
            }
            tx.commit()?;
            total_folders += 1;
        }

        // Build walk roots: full root OR deduplicated targeted dirty subpaths under this root.
        let walk_roots: Vec<PathBuf> = match targeted_for_root {
            None => vec![PathBuf::from(&root.path)],
            Some(dirty_paths) => {
                let mut valid_dirs: Vec<PathBuf> = Vec::new();
                for dp in dirty_paths {
                    if let Ok(norm_dp) = normalize_path_str(&dp.to_string_lossy())
                        && matches!(
                            compare_paths(&norm_dp, &root.path),
                            PathRelation::Equal | PathRelation::ChildOf
                        )
                    {
                        let p = PathBuf::from(&norm_dp);
                        if p.exists() {
                            valid_dirs.push(p);
                        }
                    }
                }
                valid_dirs
            }
        };

        for walk_root in &walk_roots {
            if coordinator.check_pause_and_cancel() {
                root_cancelled = true;
                break;
            }
            let skipped_counter = total_skipped_dirs.clone();
            let walker = WalkDir::new(walk_root)
                .follow_links(false)
                .into_iter()
                .filter_entry(move |entry| {
                    if entry.depth() == 0 {
                        return true;
                    }
                    if entry.file_type().is_symlink() {
                        if entry.path().is_dir() {
                            skipped_counter.fetch_add(1, Ordering::Relaxed);
                        }
                        return false;
                    }
                    if entry.file_type().is_dir() {
                        let name = entry.file_name().to_string_lossy();
                        if is_excluded_dir_name(&name, custom_exclusions) {
                            skipped_counter.fetch_add(1, Ordering::Relaxed);
                            return false;
                        }
                    }
                    true
                });

            for entry_res in walker {
                if coordinator.check_pause_and_cancel() {
                    root_cancelled = true;
                    break;
                }

                let entry = match entry_res {
                    Ok(e) => e,
                    Err(walk_err) => {
                        let err_path = walk_err.path().map(|p| p.to_string_lossy().into_owned());
                        let is_root_err = walk_err.depth() == 0;
                        let severity = if is_root_err { "error" } else { "warning" };
                        let detail = walk_err.to_string();
                        total_errors += 1;

                        if let Some(ref p) = err_path
                            && let Ok(norm) = normalize_path_str(p)
                        {
                            inaccessible_prefixes.push(path_comparison_key(&norm));
                        }
                        if !is_root_err {
                            total_skipped_dirs.fetch_add(1, Ordering::Relaxed);
                        }

                        record_activity(
                            &conn,
                            session_id,
                            if is_root_err {
                                "root_read_error"
                            } else {
                                "folder_skipped"
                            },
                            &detail,
                            err_path.as_deref(),
                            severity,
                        );
                        log_seq += 1;
                        sink.emit_log(&ScanLogEvent {
                            id: format!("walk-{}-{}", session_id, log_seq),
                            severity: severity.into(),
                            title: if is_root_err {
                                "Drive read error".into()
                            } else {
                                "Skipped inaccessible folder".into()
                            },
                            path: err_path,
                            detail,
                        });

                        if is_root_err {
                            root_had_fatal_error = true;
                            any_root_failed = true;
                            break;
                        }
                        continue;
                    }
                };

                if entry.file_type().is_symlink() {
                    continue;
                }

                total_items += 1;

                if entry.file_type().is_dir() {
                    if entry.depth() > 0 {
                        total_folders += 1;
                        if last_emit.elapsed().as_millis() >= 120 {
                            let dir_str = entry.path().to_string_lossy().into_owned();
                            let processed = total_photos + batch.len() as u64;
                            let est_pct = estimate_incremental_progress(
                                scan_mode,
                                expected_photos,
                                processed,
                            );
                            let snap = coordinator.update_status(|s| {
                                if s.state != "paused" {
                                    s.state = "scanning".into();
                                }
                                s.progress_percent = est_pct;
                                s.phase_index = 1;
                                s.current_path = Some(dir_str);
                                s.items_inspected = total_items;
                                s.photos_indexed = processed;
                                s.images_inserted = total_inserted;
                                s.images_updated = total_updated;
                                s.images_missing = total_missing;
                                s.folders_visited = total_folders;
                                s.directories_skipped = total_skipped_dirs.load(Ordering::Relaxed);
                                s.error_count = total_errors;
                                s.elapsed_sec = started.elapsed().as_secs();
                            });
                            sink.emit_progress(&snap);
                            last_emit = Instant::now();
                        }
                    }
                    continue;
                }

                if !entry.file_type().is_file() || !is_supported_photo_extension(entry.path()) {
                    continue;
                }

                let meta = match entry.metadata() {
                    Ok(m) => m,
                    Err(meta_err) => {
                        total_errors += 1;
                        let p_str = entry.path().to_string_lossy().into_owned();
                        if let Ok(norm) = normalize_path_str(&p_str) {
                            inaccessible_prefixes.push(path_comparison_key(&norm));
                        }
                        let detail = meta_err.to_string();
                        record_activity(
                            &conn,
                            session_id,
                            "file_metadata_error",
                            &detail,
                            Some(&p_str),
                            "warning",
                        );
                        log_seq += 1;
                        sink.emit_log(&ScanLogEvent {
                            id: format!("meta-{}-{}", session_id, log_seq),
                            severity: "warning".into(),
                            title: "Skipped unreadable image metadata".into(),
                            path: Some(p_str),
                            detail,
                        });
                        continue;
                    }
                };

                let norm_photo = match normalize_path_str(&entry.path().to_string_lossy()) {
                    Ok(p) => p,
                    Err(_) => continue,
                };
                let folder_path = entry
                    .path()
                    .parent()
                    .and_then(|p| normalize_path_str(&p.to_string_lossy()).ok())
                    .unwrap_or_else(|| root.path.clone());
                let file_name = entry.file_name().to_string_lossy().into_owned();
                let extension = entry
                    .path()
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|s| s.to_ascii_lowercase())
                    .unwrap_or_default();
                let modified_at = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);

                batch.push(PendingPhoto {
                    folder_path,
                    photo_path: norm_photo.clone(),
                    file_name,
                    extension,
                    size_bytes: meta.len() as i64,
                    modified_at,
                });

                if batch.len() >= BATCH_SIZE {
                    match flush_photo_batch(
                        &mut conn,
                        coordinator,
                        policy,
                        root.id,
                        &root.path,
                        session_id,
                        &mut batch,
                        &mut folder_cache,
                    ) {
                        Ok(counts) => {
                            total_photos += counts.written;
                            total_inserted += counts.inserted;
                            total_updated += counts.updated;
                            total_content_updated += counts.content_updated;
                            total_unchanged_skipped += counts.unchanged_skipped;
                            total_files_verified += counts.files_verified;
                            total_files_rehashed += counts.files_rehashed;
                            total_metadata_updated += counts.metadata_updated;
                            total_errors += counts.hash_errors;
                            inaccessible_prefixes.extend(counts.protected_paths);
                            for (err_path, detail) in counts.io_errors {
                                record_activity(
                                    &conn,
                                    session_id,
                                    "file_read_error",
                                    &detail,
                                    Some(&err_path),
                                    "warning",
                                );
                                log_seq += 1;
                                sink.emit_log(&ScanLogEvent {
                                    id: format!("hash-{}-{}", session_id, log_seq),
                                    severity: "warning".into(),
                                    title: "Skipped unreadable image file".into(),
                                    path: Some(err_path),
                                    detail,
                                });
                            }
                        }
                        Err(e) => {
                            fatal_error = Some(e.to_string());
                            root_had_fatal_error = true;
                            any_root_failed = true;
                            total_errors += 1;
                            break;
                        }
                    }
                    if coordinator.is_cancelled() {
                        root_cancelled = true;
                        break;
                    }
                }

                if last_emit.elapsed().as_millis() >= 120 {
                    let processed = total_photos + batch.len() as u64;
                    let est_pct =
                        estimate_incremental_progress(scan_mode, expected_photos, processed);
                    let snap = coordinator.update_status(|s| {
                        if s.state != "paused" {
                            s.state = "scanning".into();
                        }
                        s.progress_percent = est_pct;
                        s.phase_index = 2;
                        s.current_path = Some(norm_photo.clone());
                        s.items_inspected = total_items;
                        s.photos_indexed = processed;
                        s.images_inserted = total_inserted;
                        s.images_updated = total_updated;
                        s.images_missing = total_missing;
                        s.unchanged_skipped = total_unchanged_skipped;
                        s.files_verified = total_files_verified;
                        s.files_rehashed = total_files_rehashed;
                        s.metadata_updated = total_metadata_updated;
                        s.reconciliation_state = reconciliation_state.clone();
                        s.folders_visited = total_folders;
                        s.directories_skipped = total_skipped_dirs.load(Ordering::Relaxed);
                        s.error_count = total_errors;
                        s.elapsed_sec = started.elapsed().as_secs();
                    });
                    sink.emit_progress(&snap);
                    last_emit = Instant::now();
                }
            }
            if root_cancelled || root_had_fatal_error || coordinator.is_cancelled() {
                break;
            }
        }

        // Flush remaining photos from this root when not cancelled or failed
        if !batch.is_empty()
            && fatal_error.is_none()
            && !root_cancelled
            && !coordinator.is_cancelled()
        {
            match flush_photo_batch(
                &mut conn,
                coordinator,
                policy,
                root.id,
                &root.path,
                session_id,
                &mut batch,
                &mut folder_cache,
            ) {
                Ok(counts) => {
                    total_photos += counts.written;
                    total_inserted += counts.inserted;
                    total_updated += counts.updated;
                    total_content_updated += counts.content_updated;
                    total_unchanged_skipped += counts.unchanged_skipped;
                    total_files_verified += counts.files_verified;
                    total_files_rehashed += counts.files_rehashed;
                    total_metadata_updated += counts.metadata_updated;
                    total_errors += counts.hash_errors;
                    inaccessible_prefixes.extend(counts.protected_paths);
                    for (err_path, detail) in counts.io_errors {
                        record_activity(
                            &conn,
                            session_id,
                            "file_read_error",
                            &detail,
                            Some(&err_path),
                            "warning",
                        );
                        log_seq += 1;
                        sink.emit_log(&ScanLogEvent {
                            id: format!("hash-{}-{}", session_id, log_seq),
                            severity: "warning".into(),
                            title: "Skipped unreadable image file".into(),
                            path: Some(err_path),
                            detail,
                        });
                    }
                }
                Err(e) => {
                    fatal_error = Some(e.to_string());
                    root_had_fatal_error = true;
                    any_root_failed = true;
                    total_errors += 1;
                }
            }
        }

        // Classify traversal completeness before deciding whether root-wide
        // reconciliation is safe. Only a verified `Complete` full-root traversal may prune.
        let completeness = if root_cancelled || coordinator.is_cancelled() {
            TraversalCompleteness::Cancelled
        } else if root_had_fatal_error || fatal_error.is_some() {
            TraversalCompleteness::Failed
        } else if !is_root_accessible(root_path_obj) {
            any_root_failed = true;
            total_errors += 1;
            let msg = format!(
                "This drive or folder ('{}') became unavailable during scanning. Its indexed photos have been preserved.",
                root.path
            );
            fatal_error = Some(msg.clone());
            record_activity(
                &conn,
                session_id,
                "root_unavailable",
                &msg,
                Some(&root.path),
                "error",
            );
            log_seq += 1;
            sink.emit_log(&ScanLogEvent {
                id: format!("err-{}-{}", session_id, log_seq),
                severity: "error".into(),
                title: format!("Location disconnected: {}", root.label),
                path: Some(root.path.clone()),
                detail: msg,
            });
            TraversalCompleteness::Failed
        } else if !policy.full_root_traversal || !inaccessible_prefixes.is_empty() {
            TraversalCompleteness::Partial
        } else {
            TraversalCompleteness::Complete
        };

        // CRITICAL INVARIANT:
        // Only prune missing/deleted rows if THIS root achieved verified `Complete`
        // full-root traversal AND policy permits reconciliation.
        match completeness {
            TraversalCompleteness::Complete if policy.reconcile_missing => {
                reconciliation_state = "running".into();
                let reconcile_snap = coordinator.update_status(|s| {
                    s.reconciliation_state = reconciliation_state.clone();
                });
                sink.emit_progress(&reconcile_snap);
                match prune_stale_rows_for_completed_root(&mut conn, root.id, session_id) {
                    Ok(missing) => {
                        total_missing += missing;
                        reconciliation_state = "completed".into();
                        let _ = conn.execute(
                            "UPDATE scan_roots
                             SET initial_scan_status = 'completed',
                                 last_synced_at = unixepoch(),
                                 last_sync_error = NULL
                             WHERE id = ?1",
                            params![root.id],
                        );
                    }
                    Err(e) => {
                        reconciliation_state = "skipped".into();
                        fatal_error = Some(e.to_string());
                        any_root_failed = true;
                        total_errors += 1;
                        break;
                    }
                }
            }
            TraversalCompleteness::Complete => {
                reconciliation_state = "skipped".into();
                let _ = conn.execute(
                    "UPDATE folders
                     SET photo_count = (SELECT COUNT(*) FROM photos WHERE photos.folder_id = folders.id)
                     WHERE root_id = ?1",
                    params![root.id],
                );
            }
            TraversalCompleteness::Partial => {
                reconciliation_state = "skipped".into();
                let _ = conn.execute(
                    "UPDATE folders
                     SET photo_count = (SELECT COUNT(*) FROM photos WHERE photos.folder_id = folders.id)
                     WHERE root_id = ?1",
                    params![root.id],
                );
                if policy.full_root_traversal {
                    let _ = conn.execute(
                        "UPDATE scan_roots
                         SET initial_scan_status = 'partial',
                             last_synced_at = unixepoch(),
                             last_sync_error = 'Some files or subfolders could not be accessed; root-wide pruning was skipped to preserve indexed photos.'
                         WHERE id = ?1",
                        params![root.id],
                    );
                } else {
                    // Targeted Quick Scan: handle confirmed deletions ONLY for explicitly
                    // requested missing dirty paths (both individual files and deleted
                    // subdirectories, never unrelated sibling records).
                    if let Some(dirty_paths) = targeted_for_root
                        && is_root_accessible(root_path_obj)
                    {
                        let sep = std::path::MAIN_SEPARATOR;
                        for dp in dirty_paths {
                            if !dp.exists()
                                && let Ok(norm_dp) = normalize_path_str(&dp.to_string_lossy())
                                && compare_paths(&norm_dp, &root.path) == PathRelation::ChildOf
                            {
                                let dp_key = path_comparison_key(&norm_dp);
                                let escaped_prefix = dp_key
                                    .replace('\\', r"\\")
                                    .replace('%', r"\%")
                                    .replace('_', r"\_");
                                let sep_esc = if sep == '\\' { r"\\" } else { "/" };
                                let like_pat = format!("{}{}%", escaped_prefix, sep_esc);

                                let deleted_exact = conn
                                    .execute(
                                        "DELETE FROM photos
                                         WHERE path_key = ?1
                                           AND folder_id IN (SELECT id FROM folders WHERE root_id = ?2)",
                                        params![&dp_key, root.id],
                                    )
                                    .unwrap_or(0);
                                let deleted_under_dir = conn
                                    .execute(
                                        "DELETE FROM photos
                                         WHERE folder_id IN (
                                             SELECT id FROM folders
                                             WHERE root_id = ?1
                                               AND (path_key = ?2 OR path_key LIKE ?3 ESCAPE '\\')
                                         )",
                                        params![root.id, &dp_key, &like_pat],
                                    )
                                    .unwrap_or(0);
                                let _ = conn.execute(
                                    "DELETE FROM folders
                                     WHERE root_id = ?1
                                       AND (path_key = ?2 OR path_key LIKE ?3 ESCAPE '\\')",
                                    params![root.id, &dp_key, &like_pat],
                                );
                                total_missing += (deleted_exact + deleted_under_dir) as u64;
                            }
                        }
                        let _ = conn.execute(
                            "UPDATE folders
                             SET photo_count = (SELECT COUNT(*) FROM photos WHERE photos.folder_id = folders.id)
                             WHERE root_id = ?1",
                            params![root.id],
                        );
                    }
                    let _ = conn.execute(
                        "UPDATE scan_roots SET last_synced_at = unixepoch() WHERE id = ?1",
                        params![root.id],
                    );
                }
            }
            TraversalCompleteness::Cancelled => {
                reconciliation_state = "skipped".into();
                // Reset in_progress back to pending so incomplete initial scans are retried
                let _ = conn.execute(
                    "UPDATE scan_roots
                     SET initial_scan_status = CASE
                         WHEN initial_scan_status = 'in_progress' THEN 'pending'
                         ELSE initial_scan_status
                     END
                     WHERE id = ?1",
                    params![root.id],
                );
            }
            TraversalCompleteness::Failed => {
                reconciliation_state = "skipped".into();
                let _ = conn.execute(
                    "UPDATE scan_roots
                     SET initial_scan_status = CASE
                         WHEN initial_scan_status = 'in_progress' THEN 'failed'
                         ELSE initial_scan_status
                     END,
                     last_sync_error = ?1
                     WHERE id = ?2",
                    params![fatal_error.as_deref(), root.id],
                );
            }
        }

        if root_cancelled || coordinator.is_cancelled() || fatal_error.is_some() {
            break;
        }

        let est_pct = estimate_incremental_progress(scan_mode, expected_photos, total_photos);
        let snap = coordinator.update_status(|s| {
            s.state = "scanning".into();
            s.progress_percent = est_pct;
            s.phase_index = 3;
            s.current_path = Some(root.path.clone());
            s.items_inspected = total_items;
            s.photos_indexed = total_photos;
            s.images_inserted = total_inserted;
            s.images_updated = total_updated;
            s.images_missing = total_missing;
            s.unchanged_skipped = total_unchanged_skipped;
            s.files_verified = total_files_verified;
            s.files_rehashed = total_files_rehashed;
            s.metadata_updated = total_metadata_updated;
            s.reconciliation_state = reconciliation_state.clone();
            s.folders_visited = total_folders;
            s.directories_skipped = total_skipped_dirs.load(Ordering::Relaxed);
            s.error_count = total_errors;
            s.elapsed_sec = started.elapsed().as_secs();
        });
        sink.emit_progress(&snap);
    }

    // DATA-004 & L-2: Trigger bounded background orphan cleanup, LRU cache
    // eviction, and low-priority thumbnail pre-warming after a clean scan.
    // Metadata-only updates (where content_hash did not change) never trigger thumbnail churn.
    if let Some(cache_dir) = thumb_cache_dir
        && !coordinator.is_cancelled()
        && !any_root_failed
        && fatal_error.is_none()
        && (total_missing > 0 || total_content_updated > 0 || total_inserted > 0)
    {
        let db_path_bg = db_path.to_path_buf();
        let cache_dir_bg = cache_dir.to_path_buf();
        let should_cleanup = total_missing > 0 || total_content_updated > 0;
        let should_prewarm = total_inserted > 0 || total_content_updated > 0;
        std::thread::spawn(move || {
            if let Ok(ro_conn) = crate::db::open_read_only(&db_path_bg) {
                if should_cleanup {
                    let _ = crate::thumbnails::cleanup_orphaned_thumbnails(&ro_conn, &cache_dir_bg);
                }
                if should_prewarm {
                    let cancel = AtomicBool::new(false);
                    let _ = crate::thumbnails::prewarm_recent_thumbnails(
                        &ro_conn,
                        &cache_dir_bg,
                        60,
                        &cancel,
                    );
                }
            }
            let _ = crate::thumbnails::evict_thumbnail_cache_to_budget(
                &cache_dir_bg,
                crate::thumbnails::DEFAULT_THUMB_CACHE_MAX_BYTES,
            );
        });
    }

    let skipped_dirs_final = total_skipped_dirs.load(Ordering::Relaxed);
    let was_cancelled = coordinator.is_cancelled();
    let (db_status, ui_state, pct, phase) = if was_cancelled {
        ("cancelled", "interrupted", None, 2)
    } else if any_root_failed || fatal_error.is_some() {
        ("failed", "failed", None, 2)
    } else {
        ("completed", "completed", Some(100u8), 4)
    };

    let _ = conn.execute(
        "UPDATE scan_sessions
         SET status = ?1,
             finished_at = unixepoch(),
             folders_scanned = ?2,
             photos_found = ?3,
             files_examined = ?4,
             images_inserted = ?5,
             images_updated = ?6,
             images_missing = ?7,
             directories_skipped = ?8,
             error_count = ?9,
             error = ?10
         WHERE id = ?11",
        params![
            db_status,
            total_folders as i64,
            total_photos as i64,
            total_items as i64,
            total_inserted as i64,
            total_updated as i64,
            total_missing as i64,
            skipped_dirs_final as i64,
            total_errors as i64,
            fatal_error.as_deref(),
            session_id
        ],
    );

    let summary_msg = match db_status {
        "completed" => format!(
            "Sync completed: {} new, {} updated, {} missing ({} total photos).",
            total_inserted, total_updated, total_missing, total_photos
        ),
        "cancelled" => "Scan stopped early. Previously found photos were preserved.".into(),
        _ => fatal_error.clone().unwrap_or_else(|| {
            "One or more locations could not be scanned. Previously found photos were preserved."
                .into()
        }),
    };

    record_activity(
        &conn,
        session_id,
        &format!("scan_{}", db_status),
        &summary_msg,
        None,
        if db_status == "completed" {
            "info"
        } else if db_status == "cancelled" {
            "warning"
        } else {
            "error"
        },
    );

    sink.emit_log(&ScanLogEvent {
        id: format!("end-{}", session_id),
        severity: if db_status == "completed" {
            "info".into()
        } else if db_status == "cancelled" {
            "warning".into()
        } else {
            "error".into()
        },
        title: match db_status {
            "completed" => "Scan completed".into(),
            "cancelled" => "Scan stopped".into(),
            _ => "Scan failed".into(),
        },
        path: None,
        detail: summary_msg,
    });

    let final_snap = coordinator.update_status(|s| {
        s.state = ui_state.into();
        if let Some(p) = pct {
            s.progress_percent = Some(p);
        }
        s.phase_index = phase;
        s.items_inspected = total_items;
        s.photos_indexed = total_photos;
        s.images_inserted = total_inserted;
        s.images_updated = total_updated;
        s.images_missing = total_missing;
        s.unchanged_skipped = total_unchanged_skipped;
        s.files_verified = total_files_verified;
        s.files_rehashed = total_files_rehashed;
        s.metadata_updated = total_metadata_updated;
        s.reconciliation_state = reconciliation_state.clone();
        s.folders_visited = total_folders;
        s.directories_skipped = skipped_dirs_final;
        s.error_count = total_errors;
        s.elapsed_sec = started.elapsed().as_secs();
        s.error = fatal_error.clone();
    });

    sink.emit_finished(&final_snap);
    Ok(final_snap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{self, Db};
    use crate::roots;
    use std::sync::atomic::AtomicU64;

    static SCAN_TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempScanEnv {
        dir: PathBuf,
        db_path: PathBuf,
        db: Db,
    }

    impl TempScanEnv {
        fn new(label: &str) -> Self {
            let n = SCAN_TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "picturescan_p2_{}_{}_{}",
                label,
                std::process::id(),
                n
            ));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            let db_path = dir.join("test.db");
            let db = db::open(&db_path).expect("open db");
            Self { dir, db_path, db }
        }

        fn make_root(&self, name: &str) -> (i64, PathBuf) {
            let p = self.dir.join(name);
            std::fs::create_dir_all(&p).unwrap();
            let conn = self.db.conn.lock().unwrap();
            let root = roots::add_scan_root(&conn, &p.to_string_lossy(), None).unwrap();
            (root.id, PathBuf::from(root.path))
        }

        fn write_photo(&self, dir: &Path, rel: &str, bytes: &[u8]) -> PathBuf {
            let full = dir.join(rel);
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(&full, bytes).unwrap();
            full
        }

        fn run_scan(&self) -> ScanStatusSnapshot {
            let coord = Arc::new(ScanCoordinator::new());
            coord.try_acquire().unwrap();
            run_scan_blocking(
                self.db_path.clone(),
                coord,
                Arc::new(NoopEventSink),
                None,
                vec![],
            )
            .expect("scan should run")
        }
    }

    impl Drop for TempScanEnv {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn p2_scan_001_initial_full_scan() {
        let env = TempScanEnv::new("full");
        let (_, root) = env.make_root("Library");
        for i in 0..10 {
            env.write_photo(
                &root,
                &format!("trip/img_{}.jpg", i),
                format!("data-{}", i).as_bytes(),
            );
        }
        for i in 0..5 {
            env.write_photo(
                &root,
                &format!("raw/shot_{}.ARW", i),
                format!("raw-{}", i).as_bytes(),
            );
        }
        env.write_photo(&root, "notes.txt", b"ignore me");

        let snap = env.run_scan();
        assert_eq!(snap.state, "completed");
        assert_eq!(snap.photos_indexed, 15);

        let conn = env.db.conn.lock().unwrap();
        let stats = db::library_stats(&conn).unwrap();
        assert_eq!(stats.photo_count, 15);
        assert!(stats.last_scan_at.is_some());
    }

    #[test]
    fn p2_scan_002_incremental_rescan_no_duplicates() {
        let env = TempScanEnv::new("incremental");
        let (_, root) = env.make_root("Photos");
        env.write_photo(&root, "a.jpg", b"aaa");
        env.write_photo(&root, "b.png", b"bbb");

        let first = env.run_scan();
        assert_eq!(first.photos_indexed, 2);

        env.write_photo(&root, "c.heic", b"ccc");
        let second = env.run_scan();
        assert_eq!(second.state, "completed");

        let conn = env.db.conn.lock().unwrap();
        let stats = db::library_stats(&conn).unwrap();
        assert_eq!(stats.photo_count, 3);
    }

    #[test]
    fn p2_scan_003_empty_directories() {
        let env = TempScanEnv::new("empty");
        let (_, root) = env.make_root("EmptyRoot");
        std::fs::create_dir_all(root.join("a/b/c")).unwrap();

        let snap = env.run_scan();
        assert_eq!(snap.state, "completed");
        assert_eq!(snap.photos_indexed, 0);
    }

    #[test]
    fn p2_scan_004_large_tree_with_concurrent_reads() {
        let env = TempScanEnv::new("large");
        let (_, root) = env.make_root("BigTree");
        for folder in 0..10 {
            for i in 0..35 {
                env.write_photo(
                    &root,
                    &format!("f{}/p_{}.jpg", folder, i),
                    format!("img-{}-{}", folder, i).as_bytes(),
                );
            }
        }

        let coord = Arc::new(ScanCoordinator::new());
        coord.try_acquire().unwrap();
        let db_path = env.db_path.clone();
        let coord_worker = coord.clone();
        let handle = std::thread::spawn(move || {
            run_scan_blocking(db_path, coord_worker, Arc::new(NoopEventSink), None, vec![])
        });

        // Poll library_stats concurrently while worker writes in WAL mode
        for _ in 0..10 {
            let conn = env.db.conn.lock().unwrap();
            let _ = db::library_stats(&conn).expect("concurrent WAL read must not SQLITE_BUSY");
        }

        let snap = handle.join().unwrap().unwrap();
        assert_eq!(snap.state, "completed");
        assert_eq!(snap.photos_indexed, 350);
    }

    #[test]
    fn p2_scan_005_case_insensitive_extension_detection() {
        assert!(is_supported_photo_extension(Path::new("a.jpg")));
        assert!(is_supported_photo_extension(Path::new("a.JPG")));
        assert!(is_supported_photo_extension(Path::new("a.HeIc")));
        assert!(is_supported_photo_extension(Path::new("a.ARW")));
        assert!(is_supported_photo_extension(Path::new("a.dng")));
        assert!(!is_supported_photo_extension(Path::new("readme.txt")));
        assert!(!is_supported_photo_extension(Path::new("app.exe")));
        assert!(!is_supported_photo_extension(Path::new("no_extension")));
    }

    #[test]
    fn p2_scan_006_exclusion_rules() {
        let env = TempScanEnv::new("exclusions");
        let (_, root) = env.make_root("Proj");
        env.write_photo(&root, "good.jpg", b"good");
        env.write_photo(&root, "node_modules/bad.jpg", b"bad");
        env.write_photo(&root, ".git/hidden.png", b"bad2");
        env.write_photo(&root, "CustomSkip/skip.jpg", b"bad3");

        let coord = Arc::new(ScanCoordinator::new());
        coord.try_acquire().unwrap();
        let snap = run_scan_blocking(
            env.db_path.clone(),
            coord,
            Arc::new(NoopEventSink),
            None,
            vec!["CustomSkip".into()],
        )
        .unwrap();

        assert_eq!(snap.state, "completed");
        assert_eq!(snap.photos_indexed, 1);
    }

    #[test]
    fn p2_scan_008_unavailable_root_preserves_existing_photos() {
        let env = TempScanEnv::new("unavail");
        let (_, root) = env.make_root("Removable");
        env.write_photo(&root, "keep1.jpg", b"111");
        env.write_photo(&root, "keep2.jpg", b"222");

        assert_eq!(env.run_scan().photos_indexed, 2);

        // Simulate drive disconnection by removing the root directory
        std::fs::remove_dir_all(&root).unwrap();

        let snap = env.run_scan();
        assert_eq!(snap.state, "failed");

        // Existing indexed photos MUST remain intact
        let conn = env.db.conn.lock().unwrap();
        assert_eq!(db::library_stats(&conn).unwrap().photo_count, 2);
    }

    #[test]
    fn p2_scan_009_delete_modify_rename_move_on_rescan() {
        let env = TempScanEnv::new("mutations");
        let (_, root) = env.make_root("Work");
        let p_del = env.write_photo(&root, "delete_me.jpg", b"del");
        let p_mod = env.write_photo(&root, "modify_me.jpg", b"v1");
        let p_ren = env.write_photo(&root, "old_name.jpg", b"ren");
        let p_mov = env.write_photo(&root, "a/move_me.jpg", b"mov");

        assert_eq!(env.run_scan().photos_indexed, 4);

        // Apply filesystem mutations
        std::fs::remove_file(&p_del).unwrap();
        std::fs::write(&p_mod, b"version-2-longer-content").unwrap();
        std::fs::rename(&p_ren, root.join("new_name.jpg")).unwrap();
        std::fs::create_dir_all(root.join("b")).unwrap();
        std::fs::rename(&p_mov, root.join("b/move_me.jpg")).unwrap();

        let snap = env.run_scan();
        assert_eq!(snap.state, "completed");

        let conn = env.db.conn.lock().unwrap();
        let stats = db::library_stats(&conn).unwrap();
        assert_eq!(stats.photo_count, 3);

        let names: Vec<String> = {
            let mut stmt = conn
                .prepare("SELECT file_name FROM photos ORDER BY file_name")
                .unwrap();
            stmt.query_map([], |r| r.get(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        assert_eq!(names, vec!["modify_me.jpg", "move_me.jpg", "new_name.jpg"]);
    }

    #[test]
    fn p2_scan_010_and_011_cancel_preserves_unvisited_photos() {
        let env = TempScanEnv::new("cancel_safe");
        let (_, root) = env.make_root("CancelTest");
        for i in 0..20 {
            env.write_photo(
                &root,
                &format!("img_{:02}.jpg", i),
                format!("d{}", i).as_bytes(),
            );
        }
        assert_eq!(env.run_scan().photos_indexed, 20);

        // Start a second scan already marked cancelled -> must NOT delete any of the 20 photos
        let coord = Arc::new(ScanCoordinator::new());
        coord.try_acquire().unwrap();
        coord.cancel().unwrap();

        let snap = run_scan_blocking(
            env.db_path.clone(),
            coord,
            Arc::new(NoopEventSink),
            None,
            vec![],
        )
        .unwrap();
        assert_eq!(snap.state, "interrupted");

        let conn = env.db.conn.lock().unwrap();
        assert_eq!(
            db::library_stats(&conn).unwrap().photo_count,
            20,
            "cancelled scan must NEVER delete unvisited photos"
        );
    }

    #[test]
    fn p2_scan_012_abrupt_shutdown_reconciles_running_session() {
        let env = TempScanEnv::new("recovery");
        let (_, root) = env.make_root("CrashTest");
        env.write_photo(&root, "safe.jpg", b"safe");
        assert_eq!(env.run_scan().photos_indexed, 1);

        // Simulate a crashed session left in 'running' state
        {
            let conn = env.db.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO scan_sessions (status, folders_scanned, photos_found) VALUES ('running', 0, 0)",
                [],
            )
            .unwrap();
        }

        // Re-opening DB triggers reconcile_interrupted_sessions
        let reopened = db::open(&env.db_path).expect("reopen");
        let conn = reopened.conn.lock().unwrap();

        let still_running: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM scan_sessions WHERE status = 'running'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(still_running, 0);
        assert_eq!(db::library_stats(&conn).unwrap().photo_count, 1);
    }

    #[test]
    fn p2_scan_013_duplicate_discovery_via_blake3_hash() {
        let env = TempScanEnv::new("dups");
        let (_, root) = env.make_root("DupRoot");
        env.write_photo(&root, "a/one.jpg", b"identical-photo-payload");
        env.write_photo(&root, "b/two.jpg", b"identical-photo-payload");
        env.write_photo(&root, "c/unique.jpg", b"different-photo-payload");

        assert_eq!(env.run_scan().photos_indexed, 3);

        let conn = env.db.conn.lock().unwrap();
        let stats = db::library_stats(&conn).unwrap();
        assert_eq!(stats.photo_count, 3);
        assert_eq!(stats.duplicate_count, 1);
        assert_eq!(
            stats.recoverable_bytes,
            b"identical-photo-payload".len() as i64
        );
    }

    #[test]
    fn p2_scan_015_concurrent_scan_prevented() {
        let coord = ScanCoordinator::new();
        coord.try_acquire().expect("first acquire");
        let second = coord.try_acquire();
        assert!(matches!(second, Err(AppError::ScanAlreadyRunning(_))));
        coord.release();
        coord.try_acquire().expect("re-acquire after release");
        coord.release();
    }

    #[test]
    fn p2_sync_007_completed_root_pruning_removes_unseen_photos() {
        let env = TempScanEnv::new("completed_prune");
        let (root_id, root) = env.make_root("PruneRoot");
        let kept_photo = env.write_photo(&root, "open/kept.jpg", b"kept");
        let deleted_photo = env.write_photo(&root, "open/gone.jpg", b"gone");

        assert_eq!(env.run_scan().photos_indexed, 2);

        // Simulate a completed session where only `open/kept.jpg` was seen.
        let mut conn = env.db.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO scan_sessions (status, scan_mode, folders_scanned, photos_found)
             VALUES ('running', 'incremental', 1, 0)",
            [],
        )
        .unwrap();
        let new_session = conn.last_insert_rowid();
        conn.execute(
            "UPDATE photos SET last_seen_session_id = ?1 WHERE file_name = 'kept.jpg'",
            params![new_session],
        )
        .unwrap();
        conn.execute(
            "UPDATE folders SET last_seen_session_id = ?1 WHERE root_id = ?2",
            params![new_session, root_id],
        )
        .unwrap();

        let missing = prune_stale_rows_for_completed_root(&mut conn, root_id, new_session).unwrap();

        assert_eq!(missing, 1);
        let remaining: Vec<String> = conn
            .prepare("SELECT file_name FROM photos")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(remaining, vec!["kept.jpg"]);
        let _ = (kept_photo, deleted_photo);
    }

    #[test]
    fn data_001_empty_subdirectories_do_not_bloat_folders() {
        let env = TempScanEnv::new("data_001");
        let (_, root) = env.make_root("SparseDrive");
        for i in 0..200 {
            std::fs::create_dir_all(root.join(format!("empty_{:03}/nested", i))).unwrap();
        }
        env.write_photo(&root, "albums/2026/shot.jpg", b"photo-bytes");

        let snap = env.run_scan();
        assert_eq!(snap.state, "completed");
        assert_eq!(snap.photos_indexed, 1);
        assert!(snap.folders_visited >= 400);

        let conn = env.db.conn.lock().unwrap();
        let folder_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM folders", [], |r| r.get(0))
            .unwrap();
        // Only root + albums + albums/2026 should exist; none of the 400 empty dirs.
        assert_eq!(folder_count, 3);
    }

    #[test]
    fn func_001_expanded_extensions_recognized() {
        let all_supported = [
            "a.jpg", "a.JPEG", "a.heic", "a.HEIF", "a.png", "a.webp", "a.bmp", "a.GIF", "a.tiff",
            "a.TIF", "a.arw", "a.CR2", "a.cr3", "a.nef", "a.NRW", "a.raf", "a.dng", "a.srf",
            "a.sr2", "a.ORF", "a.rw2", "a.PEF",
        ];
        for name in all_supported {
            assert!(
                is_supported_photo_extension(Path::new(name)),
                "expected {} to be supported",
                name
            );
        }
        for ext in [
            "cr2", "nrw", "srf", "sr2", "orf", "rw2", "pef", "ARW", "CR3", "DNG",
        ] {
            assert!(is_raw_extension(ext));
        }
        assert!(is_heic_extension("heic"));
        assert!(is_heic_extension("HEIF"));
        assert!(!is_raw_extension("jpg"));
        assert!(!is_heic_extension("png"));
    }

    #[test]
    fn test_001_pause_and_resume_completes_scan() {
        let env = TempScanEnv::new("pause_resume");
        let (_, root) = env.make_root("PauseLib");
        for i in 0..30 {
            env.write_photo(
                &root,
                &format!("p_{:02}.jpg", i),
                format!("payload-{}", i).as_bytes(),
            );
        }

        let coord = Arc::new(ScanCoordinator::new());
        coord.try_acquire().unwrap();
        // Pause immediately before worker enters traversal loop
        let paused_snap = coord.pause().unwrap();
        assert!(coord.is_running());
        let _ = paused_snap;

        let db_path = env.db_path.clone();
        let coord_worker = coord.clone();
        let handle = std::thread::spawn(move || {
            run_scan_blocking(db_path, coord_worker, Arc::new(NoopEventSink), None, vec![])
        });

        // Give worker time to hit the pause gate and confirm it stays running (paused)
        std::thread::sleep(std::time::Duration::from_millis(60));
        assert!(
            coord.is_running(),
            "scan should remain blocked while paused"
        );

        // Resume and assert completion
        let resumed = coord.resume().unwrap();
        assert_ne!(resumed.state, "paused");

        let final_snap = handle.join().unwrap().unwrap();
        assert_eq!(final_snap.state, "completed");
        assert_eq!(final_snap.photos_indexed, 30);
    }

    #[test]
    fn test_001_cancel_while_paused_unblocks_and_preserves_photos() {
        let env = TempScanEnv::new("cancel_paused");
        let (_, root) = env.make_root("PauseCancelLib");
        for i in 0..10 {
            env.write_photo(
                &root,
                &format!("keep_{:02}.jpg", i),
                format!("keep-{}", i).as_bytes(),
            );
        }
        assert_eq!(env.run_scan().photos_indexed, 10);

        let coord = Arc::new(ScanCoordinator::new());
        coord.try_acquire().unwrap();
        coord.pause().unwrap();

        let db_path = env.db_path.clone();
        let coord_worker = coord.clone();
        let handle = std::thread::spawn(move || {
            run_scan_blocking(db_path, coord_worker, Arc::new(NoopEventSink), None, vec![])
        });

        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(coord.is_running());

        coord.cancel().unwrap();
        let snap = handle.join().unwrap().unwrap();
        assert_eq!(snap.state, "interrupted");

        let conn = env.db.conn.lock().unwrap();
        assert_eq!(db::library_stats(&conn).unwrap().photo_count, 10);
    }

    #[test]
    #[ignore = "Large-library benchmark; run with: cargo test --release bench_001 -- --ignored --nocapture"]
    fn bench_001_scan_and_query_10k_photos() {
        let env = TempScanEnv::new("bench_10k");
        let (_, root) = env.make_root("Bench10k");
        for folder in 0..100 {
            for i in 0..100 {
                env.write_photo(
                    &root,
                    &format!("album_{:03}/img_{:03}.jpg", folder, i),
                    format!("synthetic-photo-{}-{}", folder, i).as_bytes(),
                );
            }
        }

        let t0 = Instant::now();
        let initial = env.run_scan();
        let initial_ms = t0.elapsed().as_millis();
        assert_eq!(initial.state, "completed");
        assert_eq!(initial.photos_indexed, 10_000);

        let t1 = Instant::now();
        let incremental = env.run_scan();
        let incremental_ms = t1.elapsed().as_millis();
        assert_eq!(incremental.state, "completed");

        let conn = env.db.conn.lock().unwrap();
        let t2 = Instant::now();
        let stats = db::library_stats(&conn).unwrap();
        let stats_ms = t2.elapsed().as_millis();
        assert_eq!(stats.photo_count, 10_000);

        let t3 = Instant::now();
        let page =
            crate::library::list_photos(&conn, None, Some("all"), Some("date-desc"), None, 60, 0)
                .unwrap();
        let query_ms = t3.elapsed().as_millis();
        assert_eq!(page.items.len(), 60);
        assert_eq!(page.total, 10_000);

        println!(
            "[BENCH 10k] initial_scan={}ms incremental_scan={}ms library_stats={}ms list_photos={}ms",
            initial_ms, incremental_ms, stats_ms, query_ms
        );
    }

    #[test]
    fn data_002_and_data_003_rename_and_move_preserve_favorite() {
        let env = TempScanEnv::new("fav_preserve");
        let (_, root) = env.make_root("FavLib");
        let p_case = env.write_photo(&root, "Photo.JPG", b"case-rename-payload");
        let p_move = env.write_photo(&root, "a/travel.jpg", b"move-favorite-payload");

        assert_eq!(env.run_scan().photos_indexed, 2);

        // Mark both photos as favorite
        let orig_case_id: i64 = {
            let conn = env.db.conn.lock().unwrap();
            conn.execute("UPDATE photos SET favorite = 1", []).unwrap();
            conn.query_row(
                "SELECT id FROM photos WHERE file_name = 'Photo.JPG'",
                [],
                |r| r.get(0),
            )
            .unwrap()
        };

        // Case-only rename on Windows + move to another folder
        std::fs::rename(&p_case, root.join("photo.jpg")).unwrap();
        std::fs::create_dir_all(root.join("b")).unwrap();
        std::fs::rename(&p_move, root.join("b/travel_renamed.jpg")).unwrap();

        let snap = env.run_scan();
        assert_eq!(snap.state, "completed");

        let conn = env.db.conn.lock().unwrap();
        let (case_id, case_fav): (i64, i64) = conn
            .query_row(
                "SELECT id, favorite FROM photos WHERE file_name = 'photo.jpg'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        #[cfg(windows)]
        assert_eq!(
            case_id, orig_case_id,
            "case-only rename must update row in place on Windows"
        );
        #[cfg(not(windows))]
        let _ = (case_id, orig_case_id);
        assert_eq!(case_fav, 1, "case-only rename must preserve favorite");

        let move_fav: i64 = conn
            .query_row(
                "SELECT favorite FROM photos WHERE file_name = 'travel_renamed.jpg'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(move_fav, 1, "moving/renaming photo must preserve favorite");
    }

    #[test]
    fn func_006_incremental_progress_estimate_is_monotonic_and_clamped() {
        assert_eq!(
            estimate_incremental_progress(ScanMode::Initial, 100, 50),
            None
        );
        assert_eq!(
            estimate_incremental_progress(ScanMode::Incremental, 0, 10),
            None
        );
        assert_eq!(
            estimate_incremental_progress(ScanMode::Incremental, 100, 0),
            Some(0)
        );
        assert_eq!(
            estimate_incremental_progress(ScanMode::Incremental, 100, 50),
            Some(49)
        );
        assert_eq!(
            estimate_incremental_progress(ScanMode::Incremental, 100, 150),
            Some(99)
        );
    }

    #[test]
    fn recursive_indexing_all_depths_and_mixed_formats() {
        let env = TempScanEnv::new("recursive_depths");
        let (_, root) = env.make_root("Wedding");

        let expected_rel_paths = [
            "cover.jpg",
            "Edited/final-version.webp",
            "Camera A/Selected/final-photo.png",
            "Camera A/DCIM/100MEDIA/image001.JPG",
            "Camera A/DCIM/100MEDIA/image002.JPG",
            "Camera A/DCIM/101MEDIA/image003.JPG",
            "Camera B/Photos/RAW/photo001.NEF",
            "Deep/L1/L2/L3/L4/L5/L6/deepest.dng",
        ];
        for (idx, rel) in expected_rel_paths.iter().enumerate() {
            env.write_photo(&root, rel, format!("unique-payload-{}", idx).as_bytes());
        }
        // Non-image files at various depths must be ignored
        env.write_photo(&root, "README.txt", b"notes");
        env.write_photo(&root, "Camera A/DCIM/100MEDIA/clip.mp4", b"video");

        let snap = env.run_scan();
        assert_eq!(snap.state, "completed");
        assert_eq!(snap.photos_indexed, expected_rel_paths.len() as u64);

        let conn = env.db.conn.lock().unwrap();
        let stats = db::library_stats(&conn).unwrap();
        assert_eq!(stats.photo_count, expected_rel_paths.len() as i64);

        let mut names: Vec<String> = conn
            .prepare("SELECT file_name FROM photos ORDER BY file_name")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        names.sort();
        let mut expected_names = vec![
            "cover.jpg",
            "deepest.dng",
            "final-photo.png",
            "final-version.webp",
            "image001.JPG",
            "image002.JPG",
            "image003.JPG",
            "photo001.NEF",
        ];
        expected_names.sort();
        assert_eq!(names, expected_names);

        // Verify deepest folder has a valid parent chain back to root
        let mut cur_parent: Option<i64> = conn
            .query_row(
                "SELECT f.parent_id FROM photos p JOIN folders f ON f.id = p.folder_id WHERE p.file_name = 'deepest.dng'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let mut hops = 0;
        while let Some(pid) = cur_parent {
            hops += 1;
            cur_parent = conn
                .query_row(
                    "SELECT parent_id FROM folders WHERE id = ?1",
                    params![pid],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(hops <= 20, "folder parent chain must not cycle");
        }
        assert_eq!(hops, 7, "Deep/L1/L2/L3/L4/L5/L6 should be 7 hops to root");
    }

    #[cfg(windows)]
    #[test]
    fn recursive_indexing_skips_windows_junction_loops() {
        let env = TempScanEnv::new("junction_loop");
        let (_, root) = env.make_root("JunctionRoot");
        env.write_photo(&root, "nested/real.jpg", b"real-image-bytes");

        let junction = root.join("nested").join("loop_to_root");
        let status = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &junction.to_string_lossy(),
                &root.to_string_lossy(),
            ])
            .output()
            .expect("spawn mklink /J");
        assert!(
            status.status.success(),
            "mklink /J failed: {}",
            String::from_utf8_lossy(&status.stderr)
        );

        let snap = env.run_scan();
        // Clean up junction before assertions so Drop can remove temp dir cleanly
        let _ = std::fs::remove_dir(&junction);

        assert_eq!(snap.state, "completed");
        assert_eq!(snap.photos_indexed, 1);
        assert!(
            snap.directories_skipped >= 1,
            "junction directory should be counted as skipped"
        );
        let conn = env.db.conn.lock().unwrap();
        assert_eq!(db::library_stats(&conn).unwrap().photo_count, 1);
    }

    #[cfg(windows)]
    #[test]
    fn recursive_indexing_inaccessible_nested_directory_continues_scan() {
        struct AclGuard(PathBuf);
        impl Drop for AclGuard {
            fn drop(&mut self) {
                let _ = std::process::Command::new("icacls")
                    .args([&self.0.to_string_lossy(), "/remove:d", "Everyone"])
                    .output();
            }
        }

        let env = TempScanEnv::new("inaccessible_nested");
        let (_, root) = env.make_root("AclRoot");
        env.write_photo(&root, "open_a/first.jpg", b"first-photo");
        env.write_photo(&root, "restricted/hidden.jpg", b"hidden-photo");
        env.write_photo(&root, "deep/open_b/second.png", b"second-photo");

        let restricted_dir = root.join("restricted");
        let _guard = AclGuard(restricted_dir.clone());
        let deny = std::process::Command::new("icacls")
            .args([
                &restricted_dir.to_string_lossy(),
                "/deny",
                "Everyone:(OI)(CI)(RX)",
            ])
            .output()
            .expect("run icacls");
        assert!(
            deny.status.success(),
            "icacls /deny failed: {}",
            String::from_utf8_lossy(&deny.stderr)
        );

        // Only assert inaccessible behavior if the OS actually denies read_dir for this process
        if std::fs::read_dir(&restricted_dir).is_err() {
            let snap = env.run_scan();
            assert_eq!(
                snap.state, "completed",
                "inaccessible nested dir must not fail entire scan"
            );
            assert_eq!(snap.photos_indexed, 2);
            assert!(snap.directories_skipped >= 1);
            assert!(snap.error_count >= 1);

            let conn = env.db.conn.lock().unwrap();
            assert_eq!(db::library_stats(&conn).unwrap().photo_count, 2);
        }
    }

    #[test]
    fn recursive_indexing_overlapping_scan_roots_never_duplicate() {
        let env = TempScanEnv::new("overlapping_roots");
        let (_, parent_root) = env.make_root("ParentCollection");
        env.write_photo(&parent_root, "top.jpg", b"top-bytes");
        env.write_photo(&parent_root, "Sub/nested.jpg", b"nested-bytes");
        env.write_photo(&parent_root, "Sub/Deep/deep.png", b"deep-bytes");

        let child_path = parent_root.join("Sub");
        {
            let conn = env.db.conn.lock().unwrap();
            // Normal API rejects overlapping roots upfront
            assert!(matches!(
                roots::add_scan_root(&conn, &child_path.to_string_lossy(), None),
                Err(AppError::NestedRoot(_))
            ));

            // Even if an overlapping child root exists in scan_roots (e.g. legacy DB),
            // scanner deduplicates targets and indexes each file only once.
            let norm_child = normalize_path_str(&child_path.to_string_lossy()).unwrap();
            conn.execute(
                "INSERT INTO scan_roots (path, label, root_type, enabled, initial_scan_status)
                 VALUES (?1, 'Sub', 'folder', 1, 'pending')",
                params![norm_child],
            )
            .unwrap();
        }

        let snap = env.run_scan();
        assert_eq!(snap.state, "completed");
        assert_eq!(
            snap.photos_indexed, 3,
            "overlapping roots must not double-count or re-index files"
        );

        let conn = env.db.conn.lock().unwrap();
        assert_eq!(db::library_stats(&conn).unwrap().photo_count, 3);
    }

    #[test]
    fn recursive_indexing_cancellation_mid_traversal_stops_early_and_preserves_catalog() {
        struct CancelOnFirstProgress {
            coord: Arc<ScanCoordinator>,
        }
        impl ScanEventSink for CancelOnFirstProgress {
            fn emit_progress(&self, snap: &ScanStatusSnapshot) {
                if snap.phase_index >= 1 && snap.items_inspected > 0 {
                    let _ = self.coord.cancel();
                }
            }
            fn emit_log(&self, _entry: &ScanLogEvent) {}
            fn emit_finished(&self, _snapshot: &ScanStatusSnapshot) {}
        }

        let env = TempScanEnv::new("cancel_mid_recursive");
        let (_, root) = env.make_root("CancelTree");
        for d in 0..8 {
            for i in 0..40 {
                env.write_photo(
                    &root,
                    &format!("lvl1_{:02}/lvl2/img_{:03}.jpg", d, i),
                    format!("payload-{}-{}", d, i).as_bytes(),
                );
            }
        }

        // First full scan establishes 320 photos
        let full = env.run_scan();
        assert_eq!(full.state, "completed");
        assert_eq!(full.photos_indexed, 320);

        // Second scan cancels mid-traversal once walking starts
        let coord = Arc::new(ScanCoordinator::new());
        coord.try_acquire().unwrap();
        let sink = Arc::new(CancelOnFirstProgress {
            coord: Arc::clone(&coord),
        });
        // Cancel immediately after preparing/first progress or right away via another thread
        let coord_trigger = Arc::clone(&coord);
        let trigger = std::thread::spawn(move || {
            while !coord_trigger.is_cancelled() {
                if coord_trigger.snapshot().items_inspected > 0 {
                    let _ = coord_trigger.cancel();
                    break;
                }
                std::thread::yield_now();
            }
        });

        let snap = run_scan_blocking(env.db_path.clone(), coord, sink, None, vec![]).unwrap();
        let _ = trigger.join();

        assert!(
            snap.state == "interrupted" || snap.state == "completed",
            "scan must finish cleanly without error"
        );
        // Catalog must never lose unvisited photos on cancellation
        let conn = env.db.conn.lock().unwrap();
        assert_eq!(db::library_stats(&conn).unwrap().photo_count, 320);
    }

    #[test]
    fn filename_independent_discovery_all_conventions_and_raw_formats() {
        let env = TempScanEnv::new("filename_independent");
        let (_, root) = env.make_root("AnyNames");

        let valid_files = [
            // Camera prefixes (IMG, DSC, PIC, DCIM)
            "cam/IMG_001.jpg",
            "cam/DSC_0001.JPG",
            "cam/PIC001.png",
            "cam/DCIM_9999.JPEG",
            // Descriptive names
            "client/Wedding_Final.webp",
            "client/Thao_GiaKhanh_2026.jpeg",
            "client/photo-from-client.heic",
            // Numeric-only / timestamp names
            "numeric/001.jpg",
            "numeric/20261228_143000.jpg",
            // Random names & mixed-case extensions
            "random/random-name-abc.tiff",
            "random/x9k2-q7m1.GIF",
            "random/A00123.NEF",
            // Supported RAW formats (uppercase & lowercase)
            "raw/canon_old.cr2",
            "raw/CANON_NEW.CR3",
            "raw/sony_shot.ARW",
            "raw/adobe_raw.dng",
            "raw/nikon_raw.nef",
        ];

        for (idx, rel) in valid_files.iter().enumerate() {
            // Note: non-valid image bytes also confirm extension discovery is separate from decoding
            env.write_photo(&root, rel, format!("image-content-{}", idx).as_bytes());
        }

        // Unsupported extensions with camera-like prefixes must still be ignored
        env.write_photo(&root, "cam/IMG_001.txt", b"text");
        env.write_photo(&root, "cam/DSC_0002.mp4", b"video");
        env.write_photo(&root, "cam/DCIM_001.json", b"{}");

        let snap = env.run_scan();
        assert_eq!(snap.state, "completed");
        assert_eq!(snap.photos_indexed, valid_files.len() as u64);

        let conn = env.db.conn.lock().unwrap();
        let stats = db::library_stats(&conn).unwrap();
        assert_eq!(stats.photo_count, valid_files.len() as i64);

        // Verify RAW classification via library query
        let raw_page =
            crate::library::list_photos(&conn, None, Some("RAW"), None, None, 50, 0).unwrap();
        assert_eq!(
            raw_page.total, 6,
            "all 6 RAW files (NEF/CR2/CR3/ARW/DNG) must be indexed and classified as RAW"
        );
    }

    #[test]
    fn duplicate_detection_is_strictly_content_based_not_filename_based() {
        let env = TempScanEnv::new("dup_content_only");
        let (_, root) = env.make_root("DupAudit");

        // 1. Same content with completely different filenames -> DUPLICATE
        let dup_a = env.write_photo(&root, "dir_a/IMG_0001.jpg", b"identical-wedding-frame");
        env.write_photo(
            &root,
            "dir_b/Wedding_Final_v2.jpg",
            b"identical-wedding-frame",
        );

        // 2. Same filename in different directories with DIFFERENT content -> NOT duplicate
        let same_name_a = env.write_photo(&root, "cam_a/photo.jpg", b"camera-a-unique-bytes");
        env.write_photo(&root, "cam_b/photo.jpg", b"camera-b-unique-bytes");

        // 3. Similar filenames with DIFFERENT content -> NOT duplicate
        env.write_photo(&root, "similar/IMG_001.jpg", b"similar-bytes-1");
        env.write_photo(&root, "similar/IMG_001 (1).jpg", b"similar-bytes-2");
        env.write_photo(&root, "similar/IMG_001_copy.jpg", b"similar-bytes-3");

        let snap = env.run_scan();
        assert_eq!(snap.state, "completed");
        assert_eq!(snap.photos_indexed, 7);

        {
            let conn = env.db.conn.lock().unwrap();
            let stats = db::library_stats(&conn).unwrap();
            assert_eq!(
                stats.photo_count, 7,
                "all 7 distinct files must be cataloged"
            );
            assert_eq!(stats.duplicate_count, 1);
            assert_eq!(
                stats.recoverable_bytes,
                b"identical-wedding-frame".len() as i64
            );

            let dup_page =
                crate::library::list_photos(&conn, None, Some("duplicates"), None, None, 50, 0)
                    .unwrap();
            assert_eq!(dup_page.total, 2);
            let mut dup_names: Vec<String> =
                dup_page.items.iter().map(|i| i.file_name.clone()).collect();
            dup_names.sort();
            assert_eq!(dup_names, vec!["IMG_0001.jpg", "Wedding_Final_v2.jpg"]);

            // Both `cam_a/photo.jpg` and `cam_b/photo.jpg` exist and are NOT duplicates
            let all_page =
                crate::library::list_photos(&conn, None, Some("all"), None, None, 50, 0).unwrap();
            let same_named: Vec<_> = all_page
                .items
                .iter()
                .filter(|i| i.file_name == "photo.jpg")
                .collect();
            assert_eq!(same_named.len(), 2);
            assert!(same_named.iter().all(|i| !i.duplicate));
        }

        // 4. Rename both a duplicate file and a unique file without changing content
        std::fs::rename(&dup_a, root.join("dir_a/completely_unrelated_999.jpg")).unwrap();
        std::fs::rename(&same_name_a, root.join("cam_a/brand_new_name.jpg")).unwrap();

        let rescan = env.run_scan();
        assert_eq!(rescan.state, "completed");

        let conn = env.db.conn.lock().unwrap();
        let stats = db::library_stats(&conn).unwrap();
        assert_eq!(stats.photo_count, 7);
        assert_eq!(
            stats.duplicate_count, 1,
            "renaming a file must not change its content-based duplicate identity"
        );

        let dup_page =
            crate::library::list_photos(&conn, None, Some("duplicates"), None, None, 50, 0)
                .unwrap();
        let mut dup_names: Vec<String> =
            dup_page.items.iter().map(|i| i.file_name.clone()).collect();
        dup_names.sort();
        assert_eq!(
            dup_names,
            vec!["Wedding_Final_v2.jpg", "completely_unrelated_999.jpg"]
        );
    }

    fn make_valid_sample_jpeg() -> Vec<u8> {
        let mut img = image::RgbImage::new(32, 24);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = image::Rgb([((x * 7) % 255) as u8, ((y * 11) % 255) as u8, 140]);
        }
        let mut buf = std::io::Cursor::new(Vec::new());
        img.write_to(&mut buf, image::ImageFormat::Jpeg).unwrap();
        buf.into_inner()
    }

    fn make_valid_sample_png() -> Vec<u8> {
        let mut img = image::RgbImage::new(24, 24);
        for (x, y, px) in img.enumerate_pixels_mut() {
            *px = image::Rgb([60, ((x * 9) % 255) as u8, ((y * 9) % 255) as u8]);
        }
        let mut buf = std::io::Cursor::new(Vec::new());
        img.write_to(&mut buf, image::ImageFormat::Png).unwrap();
        buf.into_inner()
    }

    /// Generate a representative nested photo dataset with mixed formats,
    /// unusual filenames, ~10% deliberate duplicates, and a few corrupt payloads.
    /// Returns `(expected_duplicates, valid_thumb_sample_paths)`.
    fn populate_representative_dataset(root: &Path, total_images: usize) -> (i64, Vec<PathBuf>) {
        let base_jpeg = make_valid_sample_jpeg();
        let base_png = make_valid_sample_png();
        let dup_group_count = 10usize;
        let dup_payloads: Vec<Vec<u8>> = (0..dup_group_count)
            .map(|g| {
                let mut v = base_jpeg.clone();
                v.extend_from_slice(format!("DUP-GROUP-{:02}", g).as_bytes());
                v
            })
            .collect();

        let files_per_leaf = 200usize;
        let leaf_dirs = total_images.div_ceil(files_per_leaf).max(1);
        for d in 0..leaf_dirs {
            let rel_dir = format!("Event_{:02}/Camera_{}/DCIM_{:03}", d / 20, d % 3, d);
            std::fs::create_dir_all(root.join(rel_dir)).unwrap();
        }

        let mut dup_occurrences = [0usize; 10];
        let mut thumb_samples = Vec::with_capacity(200);

        for i in 0..total_images {
            let d = i / files_per_leaf;
            let rel_dir = format!("Event_{:02}/Camera_{}/DCIM_{:03}", d / 20, d % 3, d);

            let is_dup = i % 10 == 0;
            let (ext, payload): (&str, Vec<u8>) = if is_dup {
                let g = (i / 10) % dup_group_count;
                dup_occurrences[g] += 1;
                (
                    if i % 20 == 0 { "JPG" } else { "jpg" },
                    dup_payloads[g].clone(),
                )
            } else {
                match i % 10 {
                    1..=3 => {
                        let mut v = base_jpeg.clone();
                        v.extend_from_slice(format!("U{:07}", i).as_bytes());
                        (if i % 2 == 0 { "jpg" } else { "JPG" }, v)
                    }
                    4 | 5 => {
                        let mut v = base_png.clone();
                        v.extend_from_slice(format!("P{:07}", i).as_bytes());
                        (if i % 2 == 0 { "png" } else { "PNG" }, v)
                    }
                    6 => (
                        "webp",
                        format!("synthetic-webp-payload-{:07}", i).into_bytes(),
                    ),
                    7 => (
                        "NEF",
                        format!("synthetic-raw-nef-payload-{:07}", i).into_bytes(),
                    ),
                    8 => (
                        "ARW",
                        format!("synthetic-raw-arw-payload-{:07}", i).into_bytes(),
                    ),
                    _ => (
                        if i % 3 == 0 {
                            "heic"
                        } else if i % 3 == 1 {
                            "CR3"
                        } else {
                            "tiff"
                        },
                        format!("corrupt-or-synthetic-payload-{:07}", i).into_bytes(),
                    ),
                }
            };

            let stem = match i % 7 {
                0 => format!("IMG_{:06}", i),
                1 => format!("DSC_{:06}", i),
                2 => format!("Wedding_Final_{:06}", i),
                3 => format!("Thao_GiaKhanh_2026_{:06}", i),
                4 => format!("{:06}", i),
                5 => format!("20261228_{:06}", i),
                _ => format!("rand-x9k-{:06}", i),
            };

            let full_path = root.join(&rel_dir).join(format!("{}.{}", stem, ext));
            std::fs::write(&full_path, &payload).unwrap();

            if thumb_samples.len() < 200 && matches!(ext, "jpg" | "JPG" | "png" | "PNG") {
                thumb_samples.push(full_path);
            }
        }

        let expected_dups: i64 = dup_occurrences
            .iter()
            .map(|&c| c.saturating_sub(1) as i64)
            .sum();
        (expected_dups, thumb_samples)
    }

    #[test]
    fn scalability_1200_images_nested_mixed_formats_and_duplicates() {
        let env = TempScanEnv::new("scale_1200");
        let (_, root) = env.make_root("Collection1200");
        let (expected_dups, _) = populate_representative_dataset(&root, 1_200);

        let initial = env.run_scan();
        assert_eq!(initial.state, "completed");
        assert_eq!(
            initial.photos_indexed, 1_200,
            "must index all 1,200 images without any 1,000-image cap"
        );
        assert_eq!(initial.images_inserted, 1_200);
        assert_eq!(initial.error_count, 0);

        let conn = env.db.conn.lock().unwrap();
        let stats = db::library_stats(&conn).unwrap();
        assert_eq!(stats.photo_count, 1_200);
        assert_eq!(stats.duplicate_count, expected_dups);
        drop(conn);

        // Incremental rescan must preserve exact counts with zero new inserts/duplicates
        let rescan = env.run_scan();
        assert_eq!(rescan.state, "completed");
        assert_eq!(rescan.photos_indexed, 1_200);
        assert_eq!(rescan.images_inserted, 0);
        assert_eq!(rescan.images_updated, 0);
    }

    fn run_scalability_benchmark(label: &str, total_images: usize) {
        let env = TempScanEnv::new(label);
        let (_, root) = env.make_root(&format!("Bench_{}", label));

        let t_gen = Instant::now();
        let (expected_dups, thumb_samples) = populate_representative_dataset(&root, total_images);
        let gen_ms = t_gen.elapsed().as_millis();

        // 1. Initial full scan
        let t_init = Instant::now();
        let init_snap = {
            let coord = Arc::new(ScanCoordinator::new());
            coord.try_acquire().unwrap();
            run_scan_blocking_with_mode(
                env.db_path.clone(),
                coord,
                Arc::new(NoopEventSink),
                None,
                vec![],
                ScanMode::Initial,
            )
            .expect("initial scan")
        };
        let init_ms = t_init.elapsed().as_millis();
        assert_eq!(init_snap.state, "completed");
        assert_eq!(init_snap.photos_indexed, total_images as u64);

        // 2. Incremental rescan (unchanged files fast path)
        let t_inc = Instant::now();
        let inc_snap = env.run_scan();
        let inc_ms = t_inc.elapsed().as_millis();
        assert_eq!(inc_snap.state, "completed");
        assert_eq!(inc_snap.photos_indexed, total_images as u64);
        assert_eq!(inc_snap.images_inserted, 0);
        assert_eq!(inc_snap.images_updated, 0);

        // 3. Database query performance
        let (stats_ms, list_ms, photo_count, dup_count) = {
            let conn = env.db.conn.lock().unwrap();
            let t_stats = Instant::now();
            let stats = db::library_stats(&conn).unwrap();
            let s_ms = t_stats.elapsed().as_millis();
            let t_list = Instant::now();
            let page = crate::library::list_photos(
                &conn,
                None,
                Some("all"),
                Some("date-desc"),
                None,
                60,
                0,
            )
            .unwrap();
            let l_ms = t_list.elapsed().as_millis();
            assert_eq!(page.items.len(), 60);
            assert_eq!(page.total, total_images as i64);
            (s_ms, l_ms, stats.photo_count, stats.duplicate_count)
        };
        assert_eq!(photo_count, total_images as i64);
        assert_eq!(dup_count, expected_dups);

        // 4. Thumbnail generation throughput under bounded concurrency
        let thumb_dir = env.dir.join("thumb_bench");
        let t_thumb = Instant::now();
        std::thread::scope(|s| {
            let chunk_size = thumb_samples.len().div_ceil(4).max(1);
            for chunk in thumb_samples.chunks(chunk_size) {
                let td = &thumb_dir;
                s.spawn(move || {
                    for (idx, p) in chunk.iter().enumerate() {
                        let _ = crate::thumbnails::get_or_generate_thumbnail(
                            td,
                            p,
                            Some(&format!(
                                "bench_hash_{}_{}",
                                idx,
                                p.file_name().unwrap().to_string_lossy()
                            )),
                            Some(1),
                        )
                        .expect("valid sample thumbnail");
                    }
                });
            }
        });
        let thumb_ms = t_thumb.elapsed().as_millis().max(1);
        let thumb_per_sec = (thumb_samples.len() as f64) / (thumb_ms as f64 / 1000.0);

        // 5. Cancellation mid-scan + recovery rescan consistency
        let coord = Arc::new(ScanCoordinator::new());
        coord.try_acquire().unwrap();
        let coord_trig = Arc::clone(&coord);
        let trig = std::thread::spawn(move || {
            while coord_trig.is_running() {
                if coord_trig.snapshot().items_inspected > 0 {
                    let _ = coord_trig.cancel();
                    break;
                }
                std::thread::yield_now();
            }
        });
        let cancel_snap = run_scan_blocking(
            env.db_path.clone(),
            coord,
            Arc::new(NoopEventSink),
            None,
            vec![],
        )
        .unwrap();
        let _ = trig.join();
        let recover_snap = env.run_scan();
        assert_eq!(recover_snap.state, "completed");
        let final_count = {
            let conn = env.db.conn.lock().unwrap();
            db::library_stats(&conn).unwrap().photo_count
        };
        assert_eq!(final_count, total_images as i64);

        let init_rate = (total_images as f64) / (init_ms.max(1) as f64 / 1000.0);
        let inc_rate = (total_images as f64) / (inc_ms.max(1) as f64 / 1000.0);

        println!(
            "[SCALABILITY {}] images={} gen={}ms | initial={}ms ({:.0} img/s) | incremental={}ms ({:.0} img/s) | stats={}ms list60={}ms | thumbs={} in {}ms ({:.0} thumb/s) | dups={} errors={} skipped={} | cancel_state={} recovered_count={}",
            label,
            total_images,
            gen_ms,
            init_ms,
            init_rate,
            inc_ms,
            inc_rate,
            stats_ms,
            list_ms,
            thumb_samples.len(),
            thumb_ms,
            thumb_per_sec,
            dup_count,
            init_snap.error_count,
            init_snap.directories_skipped,
            cancel_snap.state,
            final_count
        );
    }

    #[test]
    #[ignore = "Scalability benchmark (1,000 images); run with: cargo test --release bench_scalability_1k -- --ignored --nocapture"]
    fn bench_scalability_1k() {
        run_scalability_benchmark("1k", 1_000);
    }

    #[test]
    #[ignore = "Scalability benchmark (10,000 images); run with: cargo test --release bench_scalability_10k -- --ignored --nocapture"]
    fn bench_scalability_10k() {
        run_scalability_benchmark("10k", 10_000);
    }

    #[test]
    #[ignore = "Scalability benchmark (50,000 images); run with: cargo test --release bench_scalability_50k -- --ignored --nocapture"]
    fn bench_scalability_50k() {
        run_scalability_benchmark("50k", 50_000);
    }

    #[test]
    #[ignore = "Scalability benchmark (100,000 images); run with: cargo test --release bench_scalability_100k -- --ignored --nocapture"]
    fn bench_scalability_100k() {
        run_scalability_benchmark("100k", 100_000);
    }

    #[test]
    fn drag_and_drop_imports_folders_and_individual_images_readonly() {
        let env = TempScanEnv::new("drag_drop");

        // 1. Standalone folder to drop
        let dropped_folder = env.dir.join("DroppedAlbum");
        std::fs::create_dir_all(&dropped_folder).unwrap();
        env.write_photo(&dropped_folder, "nested/shot.jpg", b"folder-photo");

        // 2. Standalone individual images + unsupported file in another folder
        let loose_dir = env.dir.join("LooseUploads");
        let img1 = env.write_photo(&loose_dir, "Wedding_Final.JPG", b"loose-img-1");
        let img2 = env.write_photo(&loose_dir, "001.NEF", b"loose-raw-2");
        let txt = env.write_photo(&loose_dir, "notes.txt", b"not-an-image");

        let raw_paths = vec![
            dropped_folder.to_string_lossy().into_owned(),
            img1.to_string_lossy().into_owned(),
            img2.to_string_lossy().into_owned(),
            txt.to_string_lossy().into_owned(),
        ];

        let res = {
            let mut conn = env.db.conn.lock().unwrap();
            import_dropped_paths(&mut conn, &raw_paths).expect("drop import should succeed")
        };

        assert_eq!(res.added_roots.len(), 1);
        assert_eq!(res.indexed_photos, 2);
        assert_eq!(res.unsupported_count, 1);
        assert!(res.first_photo_id.is_some());
        assert!(res.first_root_id.is_some());
        assert!(res.warnings.is_empty());

        // Original files must remain completely untouched
        assert_eq!(std::fs::read(&img1).unwrap(), b"loose-img-1");
        assert_eq!(std::fs::read(&img2).unwrap(), b"loose-raw-2");

        // Re-dropping the same folder recognizes it as already monitored without duplicating
        let res2 = {
            let mut conn = env.db.conn.lock().unwrap();
            import_dropped_paths(&mut conn, &[dropped_folder.to_string_lossy().into_owned()])
                .unwrap()
        };
        assert!(res2.added_roots.is_empty());
        assert_eq!(res2.already_monitored_roots.len(), 1);

        let conn = env.db.conn.lock().unwrap();
        let stats = db::library_stats(&conn).unwrap();
        assert_eq!(stats.photo_count, 2);

        // 1.2.1: Dropped images must persist metadata_status and metadata_json (never left 'not_inspected')
        let meta_rows: Vec<(String, Option<String>)> = conn
            .prepare("SELECT metadata_status, metadata_json FROM photos ORDER BY file_name ASC")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(meta_rows.len(), 2);
        for (status, json) in meta_rows {
            assert_ne!(status, "not_inspected");
            assert!(json.is_some());
        }

        // 1.2.2: Auto-registered parent root for loose dropped images is marked 'partial'
        let loose_root_status: String = conn
            .query_row(
                "SELECT initial_scan_status FROM scan_roots WHERE label = 'LooseUploads'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(loose_root_status, "partial");
    }

    #[test]
    fn stage1_def02_file_disappearing_during_hashing_no_phantom_row() {
        let env = TempScanEnv::new("s1_disappear");
        let (root_id, root) = env.make_root("DisappearRoot");
        let root_norm = normalize_path_str(&root.to_string_lossy()).unwrap();
        let ghost_path = normalize_path_str(&root.join("vanished.jpg").to_string_lossy()).unwrap();

        let coord = ScanCoordinator::new();
        let mut conn = env.db.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO scan_sessions (status, scan_mode, folders_scanned, photos_found)
             VALUES ('running', 'incremental', 1, 0)",
            [],
        )
        .unwrap();
        let session_id = conn.last_insert_rowid();

        let mut batch = vec![PendingPhoto {
            folder_path: root_norm.clone(),
            photo_path: ghost_path,
            file_name: "vanished.jpg".into(),
            extension: "jpg".into(),
            size_bytes: 1234,
            modified_at: 1000,
        }];
        let mut folder_cache = HashMap::new();
        let policy = ScanPolicy::for_mode_and_scope(ScanMode::Incremental, true);
        let counts = flush_photo_batch(
            &mut conn,
            &coord,
            policy,
            root_id,
            &root_norm,
            session_id,
            &mut batch,
            &mut folder_cache,
        )
        .expect("flush should succeed");

        assert_eq!(counts.written, 0);
        assert_eq!(counts.inserted, 0);
        assert_eq!(counts.updated, 0);
        assert_eq!(counts.hash_errors, 0);
        assert!(counts.protected_paths.is_empty());
        assert_eq!(db::library_stats(&conn).unwrap().photo_count, 0);
    }

    #[test]
    fn stage1_def02_hash_io_error_preserves_existing_and_protects_path() {
        let env = TempScanEnv::new("s1_io_err");
        let (root_id, root) = env.make_root("IoErrRoot");
        let existing_file = env.write_photo(&root, "locked.jpg", b"original-valid-bytes");
        assert_eq!(env.run_scan().photos_indexed, 1);

        // Replace file with a directory of the same name so File::open deterministically
        // returns an I/O error (PermissionDenied on Windows) rather than NotFound.
        std::fs::remove_file(&existing_file).unwrap();
        std::fs::create_dir(&existing_file).unwrap();

        let root_norm = normalize_path_str(&root.to_string_lossy()).unwrap();
        let locked_norm = normalize_path_str(&existing_file.to_string_lossy()).unwrap();

        let coord = ScanCoordinator::new();
        let mut conn = env.db.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO scan_sessions (status, scan_mode, folders_scanned, photos_found)
             VALUES ('running', 'incremental', 1, 0)",
            [],
        )
        .unwrap();
        let session_id = conn.last_insert_rowid();

        // Mark modified_at differently so Phase 1 sends it to Phase 2 hashing
        let mut batch = vec![PendingPhoto {
            folder_path: root_norm.clone(),
            photo_path: locked_norm.clone(),
            file_name: "locked.jpg".into(),
            extension: "jpg".into(),
            size_bytes: 9999,
            modified_at: 999_999,
        }];
        let mut folder_cache = HashMap::new();
        let policy = ScanPolicy::for_mode_and_scope(ScanMode::Incremental, true);
        let counts = flush_photo_batch(
            &mut conn,
            &coord,
            policy,
            root_id,
            &root_norm,
            session_id,
            &mut batch,
            &mut folder_cache,
        )
        .expect("flush should not fail fatally on single file I/O error");

        assert_eq!(counts.written, 0);
        assert_eq!(counts.updated, 0);
        assert_eq!(counts.hash_errors, 1);
        assert_eq!(
            counts.protected_paths,
            vec![path_comparison_key(&locked_norm)]
        );
        assert_eq!(counts.io_errors.len(), 1);

        // Existing catalog row must remain intact with its original non-null content_hash
        let (sz, hash): (i64, String) = conn
            .query_row(
                "SELECT size_bytes, content_hash FROM photos WHERE file_name = 'locked.jpg'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(sz, b"original-valid-bytes".len() as i64);
        assert!(!hash.is_empty());
    }

    #[test]
    fn stage1_def05_and_def06_cancel_during_hashing_and_before_commit() {
        let env = TempScanEnv::new("s1_cancel_hash");
        let (root_id, root) = env.make_root("CancelHashRoot");
        let big_payload = vec![0xABu8; 512 * 1024];
        let p1 = env.write_photo(&root, "big.jpg", &big_payload);

        // DEF-06: Cancelled flag stops hash_file_readonly_cancellable immediately
        let flag = AtomicBool::new(true);
        assert!(matches!(
            hash_file_readonly_cancellable(&p1, &flag),
            HashReadOutcome::Cancelled
        ));
        flag.store(false, Ordering::SeqCst);
        assert!(matches!(
            hash_file_readonly_cancellable(&p1, &flag),
            HashReadOutcome::Hashed(_)
        ));

        // DEF-05: Cancelled coordinator before commit yields zero committed counters
        let root_norm = normalize_path_str(&root.to_string_lossy()).unwrap();
        let p1_norm = normalize_path_str(&p1.to_string_lossy()).unwrap();
        let coord = ScanCoordinator::new();
        coord.try_acquire().unwrap();
        coord.cancel().unwrap();

        let mut conn = env.db.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO scan_sessions (status, scan_mode, folders_scanned, photos_found)
             VALUES ('running', 'incremental', 1, 0)",
            [],
        )
        .unwrap();
        let session_id = conn.last_insert_rowid();

        let mut batch = vec![PendingPhoto {
            folder_path: root_norm.clone(),
            photo_path: p1_norm,
            file_name: "big.jpg".into(),
            extension: "jpg".into(),
            size_bytes: big_payload.len() as i64,
            modified_at: 1000,
        }];
        let mut folder_cache = HashMap::new();
        let policy = ScanPolicy::for_mode_and_scope(ScanMode::Incremental, true);
        let counts = flush_photo_batch(
            &mut conn,
            &coord,
            policy,
            root_id,
            &root_norm,
            session_id,
            &mut batch,
            &mut folder_cache,
        )
        .expect("cancelled flush should succeed with zero commits");

        assert_eq!(counts.written, 0);
        assert_eq!(counts.inserted, 0);
        assert_eq!(counts.updated, 0);
        assert_eq!(db::library_stats(&conn).unwrap().photo_count, 0);
    }

    #[test]
    fn stage1_tx_failure_rolls_back_without_incrementing_counters() {
        let env = TempScanEnv::new("s1_tx_fail");
        let (_, root) = env.make_root("TxFailRoot");
        let p1 = env.write_photo(&root, "ok.jpg", b"valid-photo");
        let root_norm = normalize_path_str(&root.to_string_lossy()).unwrap();
        let p1_norm = normalize_path_str(&p1.to_string_lossy()).unwrap();

        let coord = ScanCoordinator::new();
        let mut conn = env.db.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO scan_sessions (status, scan_mode, folders_scanned, photos_found)
             VALUES ('running', 'incremental', 1, 0)",
            [],
        )
        .unwrap();
        let session_id = conn.last_insert_rowid();

        let mut batch = vec![PendingPhoto {
            folder_path: root_norm.clone(),
            photo_path: p1_norm,
            file_name: "ok.jpg".into(),
            extension: "jpg".into(),
            size_bytes: 11,
            modified_at: 1000,
        }];
        let mut folder_cache = HashMap::new();
        let policy = ScanPolicy::for_mode_and_scope(ScanMode::Incremental, true);
        // Invalid root_id (999_999) triggers FK failure inside Phase 3 transaction
        let res = flush_photo_batch(
            &mut conn,
            &coord,
            policy,
            999_999,
            &root_norm,
            session_id,
            &mut batch,
            &mut folder_cache,
        );
        assert!(res.is_err());
        assert_eq!(db::library_stats(&conn).unwrap().photo_count, 0);
    }

    #[cfg(windows)]
    #[test]
    fn stage1_def03_partial_traversal_skips_root_wide_pruning() {
        struct AclGuard(PathBuf);
        impl Drop for AclGuard {
            fn drop(&mut self) {
                let _ = std::process::Command::new("icacls")
                    .args([&self.0.to_string_lossy(), "/remove:d", "Everyone"])
                    .output();
            }
        }

        let env = TempScanEnv::new("s1_partial_no_prune");
        let (_, root) = env.make_root("PartialNoPrune");
        let kept = env.write_photo(&root, "open/keep.jpg", b"keep-bytes");
        let removed = env.write_photo(&root, "open/remove.jpg", b"remove-bytes");
        let restricted = root.join("restricted");
        std::fs::create_dir_all(&restricted).unwrap();
        env.write_photo(&root, "restricted/secret.jpg", b"secret-bytes");

        assert_eq!(env.run_scan().photos_indexed, 3);

        // Delete one accessible photo AND make restricted/ unreadable -> traversal is Partial
        std::fs::remove_file(&removed).unwrap();
        let _guard = AclGuard(restricted.clone());
        let deny = std::process::Command::new("icacls")
            .args([
                &restricted.to_string_lossy(),
                "/deny",
                "Everyone:(OI)(CI)(RX)",
            ])
            .output()
            .expect("icacls");
        assert!(deny.status.success());

        if std::fs::read_dir(&restricted).is_err() {
            let snap = env.run_scan();
            assert_eq!(snap.state, "completed");
            assert_eq!(
                snap.images_missing, 0,
                "partial traversal must skip root-wide pruning"
            );
            let conn = env.db.conn.lock().unwrap();
            assert_eq!(db::library_stats(&conn).unwrap().photo_count, 3);
            let status: String = conn
                .query_row(
                    "SELECT initial_scan_status FROM scan_roots LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(status, "partial");
        }
        let _ = kept;
    }

    #[test]
    fn stage2_quick_scan_skips_unchanged_and_detects_new_and_modified() {
        let env = TempScanEnv::new("s2_quick");
        let (_, root) = env.make_root("QuickRoot");
        env.write_photo(&root, "stay1.jpg", b"stay-one");
        env.write_photo(&root, "stay2.jpg", b"stay-two");
        let p_mod = env.write_photo(&root, "mod.jpg", b"version-1");

        // Initial discovery
        let init = {
            let coord = Arc::new(ScanCoordinator::new());
            coord.try_acquire().unwrap();
            run_scan_blocking_with_mode(
                env.db_path.clone(),
                coord,
                Arc::new(NoopEventSink),
                None,
                vec![],
                ScanMode::Initial,
            )
            .unwrap()
        };
        assert_eq!(init.scan_mode, "initial");
        assert_eq!(init.images_inserted, 3);

        // Add 1 new, modify 1 existing, keep 2 unchanged
        env.write_photo(&root, "new.jpg", b"brand-new");
        std::fs::write(&p_mod, b"version-2-longer").unwrap();

        let quick = {
            let coord = Arc::new(ScanCoordinator::new());
            coord.try_acquire().unwrap();
            run_scan_blocking_with_mode(
                env.db_path.clone(),
                coord,
                Arc::new(NoopEventSink),
                None,
                vec![],
                ScanMode::Quick,
            )
            .unwrap()
        };
        assert_eq!(quick.state, "completed");
        assert_eq!(quick.scan_mode, "quick");
        assert_eq!(quick.images_inserted, 1);
        assert_eq!(quick.images_updated, 1);
        assert_eq!(quick.unchanged_skipped, 2);
        assert_eq!(quick.files_rehashed, 0);
        assert_eq!(quick.reconciliation_state, "completed");
    }

    #[test]
    fn stage2_deep_scan_verifies_unchanged_without_churn_and_detects_same_size_mtime_tamper() {
        let env = TempScanEnv::new("s2_deep_tamper");
        let (_, root) = env.make_root("DeepRoot");
        let p_clean = env.write_photo(&root, "clean.jpg", b"AAAA-1111");
        let p_tamper = env.write_photo(&root, "tamper.jpg", b"BBBB-2222");

        assert_eq!(env.run_scan().photos_indexed, 2);

        // Mark tamper.jpg as favorite and record original ID + hash + mtime
        let (orig_id, orig_hash, orig_mtime): (i64, String, i64) = {
            let conn = env.db.conn.lock().unwrap();
            conn.execute(
                "UPDATE photos SET favorite = 1 WHERE file_name = 'tamper.jpg'",
                [],
            )
            .unwrap();
            conn.query_row(
                "SELECT id, content_hash, modified_at FROM photos WHERE file_name = 'tamper.jpg'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap()
        };

        // Deep scan with NO changes: verifies & rehashes both, updates 0 rows
        let deep_clean = {
            let coord = Arc::new(ScanCoordinator::new());
            coord.try_acquire().unwrap();
            run_scan_blocking_with_mode(
                env.db_path.clone(),
                coord,
                Arc::new(NoopEventSink),
                None,
                vec![],
                ScanMode::Deep,
            )
            .unwrap()
        };
        assert_eq!(deep_clean.state, "completed");
        assert_eq!(deep_clean.scan_mode, "deep");
        assert_eq!(deep_clean.files_verified, 2);
        assert_eq!(deep_clean.files_rehashed, 2);
        assert_eq!(deep_clean.images_updated, 0);
        assert_eq!(deep_clean.images_inserted, 0);

        // Tamper tamper.jpg with SAME byte length, then align DB modified_at to current file mtime
        // so Quick Scan cannot see the change by (size, mtime) alone.
        std::fs::write(&p_tamper, b"ZZZZ-9999").unwrap();
        let new_fs_mtime = std::fs::metadata(&p_tamper)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        {
            let conn = env.db.conn.lock().unwrap();
            conn.execute(
                "UPDATE photos SET modified_at = ?1 WHERE id = ?2",
                params![new_fs_mtime, orig_id],
            )
            .unwrap();
        }

        // Quick scan skips tamper.jpg (same size & mtime)
        let quick = {
            let coord = Arc::new(ScanCoordinator::new());
            coord.try_acquire().unwrap();
            run_scan_blocking_with_mode(
                env.db_path.clone(),
                coord,
                Arc::new(NoopEventSink),
                None,
                vec![],
                ScanMode::Quick,
            )
            .unwrap()
        };
        assert_eq!(quick.images_updated, 0);
        assert_eq!(quick.unchanged_skipped, 2);

        // Deep scan re-hashes and catches the content change while preserving ID & favorite
        let deep_tamper = {
            let coord = Arc::new(ScanCoordinator::new());
            coord.try_acquire().unwrap();
            run_scan_blocking_with_mode(
                env.db_path.clone(),
                coord,
                Arc::new(NoopEventSink),
                None,
                vec![],
                ScanMode::Deep,
            )
            .unwrap()
        };
        assert_eq!(deep_tamper.state, "completed");
        assert_eq!(deep_tamper.images_updated, 1);
        assert_eq!(deep_tamper.files_rehashed, 2);

        let conn = env.db.conn.lock().unwrap();
        let (after_id, after_hash, after_fav): (i64, String, i64) = conn
            .query_row(
                "SELECT id, content_hash, favorite FROM photos WHERE file_name = 'tamper.jpg'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(after_id, orig_id);
        assert_eq!(after_fav, 1);
        assert_ne!(after_hash, orig_hash);
        let _ = (p_clean, orig_mtime);
    }

    #[test]
    fn stage2_deep_scan_backfills_metadata_and_preserves_on_extraction_failure() {
        let env = TempScanEnv::new("s2_deep_meta");
        let (_, root) = env.make_root("MetaRoot");
        let valid_jpeg = make_valid_sample_jpeg();
        env.write_photo(&root, "real.jpg", &valid_jpeg);
        env.write_photo(&root, "synthetic.arw", b"not-a-real-raw-container");

        assert_eq!(env.run_scan().photos_indexed, 2);

        // Wipe dimensions on real.jpg (simulating missing metadata) and set custom camera
        // on synthetic.arw (where extraction is non-authoritative / unsupported).
        {
            let conn = env.db.conn.lock().unwrap();
            conn.execute(
                "UPDATE photos SET width = NULL, height = NULL WHERE file_name = 'real.jpg'",
                [],
            )
            .unwrap();
            conn.execute(
                "UPDATE photos SET camera = 'LegacyCamera' WHERE file_name = 'synthetic.arw'",
                [],
            )
            .unwrap();
        }

        let deep = {
            let coord = Arc::new(ScanCoordinator::new());
            coord.try_acquire().unwrap();
            run_scan_blocking_with_mode(
                env.db_path.clone(),
                coord,
                Arc::new(NoopEventSink),
                None,
                vec![],
                ScanMode::Deep,
            )
            .unwrap()
        };
        assert_eq!(deep.state, "completed");
        assert_eq!(deep.metadata_updated, 1);
        assert_eq!(deep.images_updated, 1);

        let conn = env.db.conn.lock().unwrap();
        let (w, h): (Option<i64>, Option<i64>) = conn
            .query_row(
                "SELECT width, height FROM photos WHERE file_name = 'real.jpg'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(w, Some(32));
        assert_eq!(h, Some(24));

        let cam: Option<String> = conn
            .query_row(
                "SELECT camera FROM photos WHERE file_name = 'synthetic.arw'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            cam.as_deref(),
            Some("LegacyCamera"),
            "non-authoritative extraction failure must preserve existing metadata"
        );
    }

    #[test]
    fn stage2_targeted_quick_scan_never_prunes_unvisited_siblings() {
        let env = TempScanEnv::new("s2_targeted");
        let (root_id, root) = env.make_root("TargetedRoot");
        env.write_photo(&root, "dir_a/a.jpg", b"aaa");
        let b_path = env.write_photo(&root, "dir_b/b.jpg", b"bbb");

        assert_eq!(env.run_scan().photos_indexed, 2);

        // Delete dir_b/b.jpg on disk and add dir_a/new.jpg, then run targeted Quick Scan on dir_a ONLY
        std::fs::remove_file(&b_path).unwrap();
        env.write_photo(&root, "dir_a/new.jpg", b"new-in-a");

        let mut scope_map = HashMap::new();
        scope_map.insert(root_id, vec![root.join("dir_a")]);

        let snap = {
            let coord = Arc::new(ScanCoordinator::new());
            coord.try_acquire().unwrap();
            run_scan_blocking_with_scope(
                env.db_path.clone(),
                coord,
                Arc::new(NoopEventSink),
                Some(vec![root_id]),
                vec![],
                ScanMode::Quick,
                ScanScope::TargetedPaths(scope_map),
                None,
            )
            .unwrap()
        };
        assert_eq!(snap.state, "completed");
        assert_eq!(snap.images_inserted, 1);
        assert_eq!(snap.images_missing, 0);
        assert_eq!(snap.reconciliation_state, "skipped");

        // dir_b/b.jpg MUST NOT be pruned because dir_b was outside the targeted scope
        let conn = env.db.conn.lock().unwrap();
        assert_eq!(db::library_stats(&conn).unwrap().photo_count, 3);
    }

    #[test]
    fn metadata_intelligence_deep_scan_detects_metadata_change_without_hash_change() {
        let env = TempScanEnv::new("meta_deep_sync");
        let (_, root) = env.make_root("MetaSyncRoot");
        let jpeg = make_valid_sample_jpeg();
        let xmp_xml = r#"<x:xmpmeta><rdf:RDF><rdf:Description tiff:Make="NIKON CORPORATION" tiff:Model="NIKON D5000" xmp:CreatorTool="Adobe Photoshop Lightroom Classic 14.0"/></rdf:RDF></x:xmpmeta>"#;
        let mut app1 = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
        app1.extend_from_slice(xmp_xml.as_bytes());
        let seg_len = (app1.len() + 2) as u16;
        let mut with_xmp = Vec::new();
        with_xmp.extend_from_slice(&jpeg[..2]);
        with_xmp.extend_from_slice(&[0xFF, 0xE1]);
        with_xmp.extend_from_slice(&seg_len.to_be_bytes());
        with_xmp.extend_from_slice(&app1);
        with_xmp.extend_from_slice(&jpeg[2..]);
        env.write_photo(&root, "nikon_lr.jpg", &with_xmp);

        let init = env.run_scan();
        assert_eq!(init.photos_indexed, 1);

        // Simulate legacy DB row where editing_software and metadata_json were missing/stale
        // while content_hash remains identical.
        let orig_hash: String = {
            let conn = env.db.conn.lock().unwrap();
            conn.execute(
                "UPDATE photos SET editing_software = NULL, metadata_status = 'not_inspected', metadata_json = NULL",
                [],
            )
            .unwrap();
            conn.query_row("SELECT content_hash FROM photos LIMIT 1", [], |r| r.get(0))
                .unwrap()
        };

        let deep = {
            let coord = Arc::new(ScanCoordinator::new());
            coord.try_acquire().unwrap();
            run_scan_blocking_with_mode(
                env.db_path.clone(),
                coord,
                Arc::new(NoopEventSink),
                None,
                vec![],
                ScanMode::Deep,
            )
            .unwrap()
        };
        assert_eq!(deep.state, "completed");
        assert_eq!(deep.metadata_updated, 1);
        assert_eq!(deep.images_updated, 1);

        let conn = env.db.conn.lock().unwrap();
        let (cam, sw, status, hash): (Option<String>, Option<String>, String, String) = conn
            .query_row(
                "SELECT camera, editing_software, metadata_status, content_hash FROM photos LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(cam.as_deref(), Some("Nikon D5000"));
        assert_eq!(sw.as_deref(), Some("Adobe Lightroom Classic 14.0"));
        assert_eq!(status, "complete");
        assert_eq!(hash, orig_hash);

        // Second Deep Scan with no changes must report 0 updates (no DB/FTS5/thumbnail churn)
        drop(conn);
        let deep2 = {
            let coord = Arc::new(ScanCoordinator::new());
            coord.try_acquire().unwrap();
            run_scan_blocking_with_mode(
                env.db_path.clone(),
                coord,
                Arc::new(NoopEventSink),
                None,
                vec![],
                ScanMode::Deep,
            )
            .unwrap()
        };
        assert_eq!(deep2.images_updated, 0);
        assert_eq!(deep2.metadata_updated, 0);
    }

    #[test]
    fn initial_scan_recognizes_untouched_original_camera_hdr_without_deep_scan() {
        let env = TempScanEnv::new("init_native_hdr");
        let (_, root) = env.make_root("NativeHdrRoot");

        let jpeg = make_valid_sample_jpeg();
        // Original camera JPEG with ISO 21496-1 APP2 gain map and NO editing software
        let app2_payload = b"urn:iso:std:iso:ts:21496:-1\0\x00\x00";
        let seg_len = (app2_payload.len() + 2) as u16;
        let mut hdr_jpg = Vec::new();
        hdr_jpg.extend_from_slice(&jpeg[..2]);
        hdr_jpg.extend_from_slice(&[0xFF, 0xE2]);
        hdr_jpg.extend_from_slice(&seg_len.to_be_bytes());
        hdr_jpg.extend_from_slice(app2_payload);
        hdr_jpg.extend_from_slice(&jpeg[2..]);
        env.write_photo(&root, "camera_original_hdr.jpg", &hdr_jpg);

        // First-time Initial Scan ONLY (no Deep Scan, no editing)
        let init = {
            let coord = Arc::new(ScanCoordinator::new());
            coord.try_acquire().unwrap();
            run_scan_blocking_with_mode(
                env.db_path.clone(),
                coord,
                Arc::new(NoopEventSink),
                None,
                vec![],
                ScanMode::Initial,
            )
            .unwrap()
        };
        assert_eq!(init.state, "completed");
        assert_eq!(init.images_inserted, 1);

        let conn = env.db.conn.lock().unwrap();
        let (sw, json_str): (Option<String>, String) = conn
            .query_row(
                "SELECT editing_software, metadata_json FROM photos LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert!(sw.is_none());
        let rich: crate::metadata::RichPhotoMetadata = serde_json::from_str(&json_str).unwrap();
        let hdr = rich
            .hdr
            .expect("HDR info must be populated on Initial Scan");
        assert_eq!(hdr.status, crate::metadata::HdrStatus::Hdr);
        assert!(hdr.is_hdr && hdr.has_gain_map);
    }
}
