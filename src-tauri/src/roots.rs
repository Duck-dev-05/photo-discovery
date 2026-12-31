//! Scan root management: path normalization, directory validation, and CRUD
//! operations against the local SQLite `scan_roots` table.

use crate::error::AppError;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::io::ErrorKind;
use std::path::Path;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ScanRoot {
    pub id: i64,
    pub path: String,
    pub label: String,
    pub root_type: String,
    pub enabled: bool,
    pub added_at: i64,
    pub photo_count: i64,
    pub total_bytes: i64,
    pub available: bool,
    pub initial_scan_status: String,
    pub last_synced_at: Option<i64>,
    pub last_sync_attempt_at: Option<i64>,
    pub last_sync_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalDrive {
    pub letter: String,
    pub path: String,
    pub label: String,
    pub available: bool,
}

/// Enumerate currently accessible local drives / mounted volumes in strict
/// read-only mode across Windows (`A:\`..`Z:\`), macOS (`/Volumes/*` + Home),
/// and Linux (`/media`, `/run/media`, `/mnt` + Home).
pub fn list_local_drives() -> Vec<LocalDrive> {
    let mut drives = Vec::new();
    #[cfg(windows)]
    {
        for letter in b'A'..=b'Z' {
            let ch = letter as char;
            let path = format!("{}:\\", ch);
            let p = Path::new(&path);
            if p.is_dir() {
                let available = std::fs::read_dir(p).is_ok();
                drives.push(LocalDrive {
                    letter: format!("{}:", ch),
                    path: path.clone(),
                    label: format!("Local Drive ({}:)", ch),
                    available,
                });
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME")
            && !home.trim().is_empty()
        {
            let p = Path::new(&home);
            if p.is_dir() {
                drives.push(LocalDrive {
                    letter: "~".into(),
                    path: home.clone(),
                    label: "Home Folder".into(),
                    available: std::fs::read_dir(p).is_ok(),
                });
            }
        }
        if let Ok(entries) = std::fs::read_dir("/Volumes") {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let path_str = p.to_string_lossy().into_owned();
                    drives.push(LocalDrive {
                        letter: name.chars().take(3).collect(),
                        path: path_str,
                        label: name,
                        available: std::fs::read_dir(&p).is_ok(),
                    });
                }
            }
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut seen = std::collections::HashSet::new();
        if let Ok(home) = std::env::var("HOME")
            && !home.trim().is_empty()
        {
            let p = Path::new(&home);
            if p.is_dir() && seen.insert(home.clone()) {
                drives.push(LocalDrive {
                    letter: "~".into(),
                    path: home.clone(),
                    label: "Home Folder".into(),
                    available: std::fs::read_dir(p).is_ok(),
                });
            }
        }

        let user = std::env::var("USER").unwrap_or_default();
        let mut mount_bases = vec!["/mnt".to_string(), "/media".to_string()];
        if !user.is_empty() {
            mount_bases.push(format!("/media/{}", user));
            mount_bases.push(format!("/run/media/{}", user));
        }
        for base in mount_bases {
            if let Ok(entries) = std::fs::read_dir(&base) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_dir() {
                        let path_str = p.to_string_lossy().into_owned();
                        if !seen.insert(path_str.clone()) {
                            continue;
                        }
                        let name = entry.file_name().to_string_lossy().into_owned();
                        // Skip `/media/<user>` parent itself when user-scoped entries exist
                        if base == "/media" && !user.is_empty() && name == user {
                            continue;
                        }
                        drives.push(LocalDrive {
                            letter: name.chars().take(3).collect(),
                            path: path_str,
                            label: name,
                            available: std::fs::read_dir(&p).is_ok(),
                        });
                    }
                }
            }
        }
    }

    drives
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathRelation {
    Equal,
    ChildOf,
    ParentOf,
    Disjoint,
}

/// Normalize a filesystem path for consistent storage and comparison.
/// On Windows: normalizes separators to `\`, strips `\\?\` verbatim prefixes,
/// uppercases the drive letter, and removes trailing separators (except `X:\`).
pub fn normalize_path_str(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidPath("Path cannot be empty.".into()));
    }

    #[cfg(windows)]
    {
        let mut s = trimmed.replace('/', "\\");
        if let Some(stripped) = s.strip_prefix(r"\\?\UNC\") {
            s = format!(r"\\{}", stripped);
        } else if let Some(stripped) = s.strip_prefix(r"\\?\") {
            s = stripped.to_string();
        }

        // Collapse repeated backslashes after optional leading UNC `\\`
        let is_unc = s.starts_with(r"\\");
        let body = if is_unc { &s[2..] } else { &s[..] };
        let mut collapsed = String::with_capacity(s.len());
        if is_unc {
            collapsed.push_str(r"\\");
        }
        let mut prev_sep = false;
        for ch in body.chars() {
            if ch == '\\' {
                if !prev_sep {
                    collapsed.push(ch);
                }
                prev_sep = true;
            } else {
                collapsed.push(ch);
                prev_sep = false;
            }
        }
        s = collapsed;

        // Uppercase drive letter if `x:` or `x:\...`
        let bytes = s.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            let drive = (bytes[0] as char).to_ascii_uppercase();
            s = format!("{}{}", drive, &s[1..]);
            if s.len() == 2 {
                s.push('\\');
            }
        }

        // Strip trailing backslashes except for drive root `X:\`
        while s.len() > 3 && s.ends_with('\\') {
            s.pop();
        }

        Ok(s)
    }

    #[cfg(not(windows))]
    {
        let mut s = trimmed.to_string();
        while s.len() > 1 && s.ends_with('/') {
            s.pop();
        }
        Ok(s)
    }
}

/// Case-folded comparison key (case-insensitive on Windows, exact on Unix).
pub fn path_comparison_key(normalized: &str) -> String {
    #[cfg(windows)]
    {
        normalized.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        normalized.to_string()
    }
}

/// Determine whether two normalized paths are equal, nested, or disjoint.
pub fn compare_paths(candidate: &str, existing: &str) -> PathRelation {
    let a = path_comparison_key(candidate);
    let b = path_comparison_key(existing);

    if a == b {
        return PathRelation::Equal;
    }

    let sep = std::path::MAIN_SEPARATOR;
    let prefix_b = if b.ends_with(sep) {
        b.clone()
    } else {
        format!("{}{}", b, sep)
    };
    if a.starts_with(&prefix_b) {
        return PathRelation::ChildOf;
    }

    let prefix_a = if a.ends_with(sep) {
        a.clone()
    } else {
        format!("{}{}", a, sep)
    };
    if b.starts_with(&prefix_a) {
        return PathRelation::ParentOf;
    }

    PathRelation::Disjoint
}

/// Validate that `raw_path` exists on disk, is a directory, and is readable.
/// Returns the canonicalized, normalized path string.
pub fn validate_directory(raw_path: &str) -> Result<String, AppError> {
    let pre_norm = normalize_path_str(raw_path)?;
    let path = Path::new(&pre_norm);

    let meta = std::fs::metadata(path).map_err(|e| match e.kind() {
        ErrorKind::NotFound => {
            AppError::NotFound(format!("Directory does not exist: {}", pre_norm))
        }
        ErrorKind::PermissionDenied => {
            AppError::PermissionDenied(format!("Permission denied: {}", pre_norm))
        }
        _ => AppError::InvalidPath(format!("Cannot access '{}': {}", pre_norm, e)),
    })?;

    if !meta.is_dir() {
        return Err(AppError::NotADirectory(format!(
            "Path is not a directory: {}",
            pre_norm
        )));
    }

    // Verify we can actually enumerate entries (catches Windows ACL read-deny)
    std::fs::read_dir(path).map_err(|e| match e.kind() {
        ErrorKind::PermissionDenied => AppError::PermissionDenied(format!(
            "Read permission denied for directory: {}",
            pre_norm
        )),
        ErrorKind::NotFound => {
            AppError::NotFound(format!("Directory does not exist: {}", pre_norm))
        }
        _ => AppError::InvalidPath(format!("Cannot read directory '{}': {}", pre_norm, e)),
    })?;

    let canonical = std::fs::canonicalize(path)
        .map_err(|e| AppError::InvalidPath(format!("Cannot resolve '{}': {}", pre_norm, e)))?;
    let canonical_str = canonical.to_string_lossy();
    normalize_path_str(&canonical_str)
}

fn default_label_for_path(normalized: &str) -> String {
    Path::new(normalized)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| normalized.to_string())
}

fn detect_root_type(normalized: &str) -> &'static str {
    let bytes = normalized.as_bytes();
    if bytes.len() == 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\' {
        return "drive";
    }
    if normalized == "/"
        || normalized.starts_with("/Volumes/")
        || normalized.starts_with("/media/")
        || normalized.starts_with("/run/media/")
        || normalized.starts_with("/mnt/")
    {
        return "drive";
    }
    "folder"
}

fn is_directory_available(path: &str) -> bool {
    let p = Path::new(path);
    p.is_dir() && std::fs::read_dir(p).is_ok()
}

pub fn list_scan_roots(conn: &Connection) -> Result<Vec<ScanRoot>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT
            r.id,
            r.path,
            COALESCE(r.label, ''),
            r.enabled,
            r.added_at,
            COALESCE(COUNT(p.id), 0) AS photo_count,
            COALESCE(SUM(p.size_bytes), 0) AS total_bytes,
            COALESCE(r.root_type, 'folder'),
            COALESCE(r.initial_scan_status, 'pending'),
            r.last_synced_at,
            r.last_sync_attempt_at,
            r.last_sync_error
         FROM scan_roots r
         LEFT JOIN folders f ON f.root_id = r.id
         LEFT JOIN photos p ON p.folder_id = f.id
         GROUP BY r.id
         ORDER BY r.added_at ASC, r.id ASC",
    )?;

    let rows = stmt.query_map([], |row| {
        let path: String = row.get(1)?;
        let raw_label: String = row.get(2)?;
        let label = if raw_label.trim().is_empty() {
            default_label_for_path(&path)
        } else {
            raw_label
        };
        let available = is_directory_available(&path);
        Ok(ScanRoot {
            id: row.get(0)?,
            path,
            label,
            enabled: row.get::<_, i64>(3)? != 0,
            added_at: row.get(4)?,
            photo_count: row.get(5)?,
            total_bytes: row.get(6)?,
            root_type: row.get(7)?,
            initial_scan_status: row.get(8)?,
            last_synced_at: row.get(9)?,
            last_sync_attempt_at: row.get(10)?,
            last_sync_error: row.get(11)?,
            available,
        })
    })?;

    let mut result = Vec::new();
    for row in rows {
        result.push(row?);
    }
    Ok(result)
}

pub fn add_scan_root(
    conn: &Connection,
    raw_path: &str,
    label: Option<&str>,
) -> Result<ScanRoot, AppError> {
    let normalized = validate_directory(raw_path)?;

    // Check duplicates and nested/overlapping roots against existing rows
    let existing_paths: Vec<String> = {
        let mut stmt = conn.prepare("SELECT path FROM scan_roots")?;
        let mapped = stmt.query_map([], |row| row.get::<_, String>(0))?;
        mapped.collect::<Result<Vec<_>, _>>()?
    };

    for existing in &existing_paths {
        match compare_paths(&normalized, existing) {
            PathRelation::Equal => {
                return Err(AppError::DuplicateRoot(format!(
                    "Folder is already monitored: {}",
                    existing
                )));
            }
            PathRelation::ChildOf => {
                return Err(AppError::NestedRoot(format!(
                    "Folder '{}' is already inside monitored root '{}'.",
                    normalized, existing
                )));
            }
            PathRelation::ParentOf => {
                return Err(AppError::NestedRoot(format!(
                    "Folder '{}' contains existing monitored root '{}'. Remove the subfolder first.",
                    normalized, existing
                )));
            }
            PathRelation::Disjoint => {}
        }
    }

    let final_label = label
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| default_label_for_path(&normalized));
    let root_type = detect_root_type(&normalized);

    let root_key = path_comparison_key(&normalized);
    conn.execute(
        "INSERT INTO scan_roots (path, path_key, label, root_type, enabled, initial_scan_status)
         VALUES (?1, ?2, ?3, ?4, 1, 'pending')",
        params![normalized, root_key, final_label, root_type],
    )?;
    let id = conn.last_insert_rowid();

    let _ = conn.execute(
        "INSERT INTO activity_events (kind, message, source, status) VALUES ('root_added', ?1, ?2, 'info')",
        params![format!("Added monitored folder '{}'", final_label), normalized],
    );

    get_scan_root_by_id(conn, id)
}

pub fn toggle_scan_root(conn: &Connection, id: i64, enabled: bool) -> Result<ScanRoot, AppError> {
    let changed = conn.execute(
        "UPDATE scan_roots SET enabled = ?1 WHERE id = ?2",
        params![if enabled { 1 } else { 0 }, id],
    )?;
    if changed == 0 {
        return Err(AppError::NotFound(format!("Scan root {} not found.", id)));
    }
    get_scan_root_by_id(conn, id)
}

/// Update the display label of a monitored scan root in SQLite (original folder
/// on disk is never renamed or modified).
pub fn update_scan_root_label(
    conn: &Connection,
    id: i64,
    raw_label: &str,
) -> Result<ScanRoot, AppError> {
    let trimmed = raw_label.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidPath(
            "Folder label cannot be empty.".into(),
        ));
    }
    let changed = conn.execute(
        "UPDATE scan_roots SET label = ?1 WHERE id = ?2",
        params![trimmed, id],
    )?;
    if changed == 0 {
        return Err(AppError::NotFound(format!("Scan root {} not found.", id)));
    }
    get_scan_root_by_id(conn, id)
}

pub fn remove_scan_root(conn: &Connection, id: i64) -> Result<(), AppError> {
    let existing_path: Option<String> = conn
        .query_row(
            "SELECT path FROM scan_roots WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )
        .optional()?;

    let Some(path) = existing_path else {
        return Err(AppError::NotFound(format!("Scan root {} not found.", id)));
    };

    conn.execute("DELETE FROM scan_roots WHERE id = ?1", params![id])?;

    let _ = conn.execute(
        "INSERT INTO activity_events (kind, message, source, status) VALUES ('root_removed', ?1, ?2, 'info')",
        params![format!("Removed monitored folder '{}'", path), path],
    );

    Ok(())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderEntry {
    pub id: i64,
    pub root_id: i64,
    pub parent_id: Option<i64>,
    pub path: String,
    pub name: String,
    pub photo_count: i64,
    pub has_children: bool,
}

/// List direct child folders under a scan root (when `parent_id` is `None`,
/// returns direct children of the root folder itself) or under a specific folder.
pub fn list_folders(
    conn: &Connection,
    root_id: i64,
    parent_id: Option<i64>,
) -> Result<Vec<FolderEntry>, AppError> {
    let target_parent_id: Option<i64> = match parent_id {
        Some(pid) => Some(pid),
        None => conn
            .query_row(
                "SELECT id FROM folders WHERE root_id = ?1 AND parent_id IS NULL LIMIT 1",
                params![root_id],
                |r| r.get(0),
            )
            .optional()?,
    };

    let Some(pid) = target_parent_id else {
        return Ok(Vec::new());
    };

    let mut stmt = conn.prepare(
        "SELECT
            f.id,
            f.root_id,
            f.parent_id,
            f.path,
            f.name,
            f.photo_count,
            EXISTS(SELECT 1 FROM folders c WHERE c.parent_id = f.id) AS has_children
         FROM folders f
         WHERE f.root_id = ?1 AND f.parent_id = ?2
         ORDER BY f.name COLLATE NOCASE ASC, f.id ASC",
    )?;
    let rows = stmt.query_map(params![root_id, pid], |r| {
        Ok(FolderEntry {
            id: r.get(0)?,
            root_id: r.get(1)?,
            parent_id: r.get(2)?,
            path: r.get(3)?,
            name: r.get(4)?,
            photo_count: r.get(5)?,
            has_children: r.get::<_, i64>(6)? != 0,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn rewrite_path_prefix(old_prefix: &str, new_prefix: &str, current: &str) -> String {
    let old_key = path_comparison_key(old_prefix);
    let cur_key = path_comparison_key(current);
    if cur_key == old_key {
        return new_prefix.to_string();
    }
    let old_trimmed = old_prefix.trim_end_matches(['\\', '/']);
    let new_trimmed = new_prefix.trim_end_matches(['\\', '/']);
    let old_trimmed_key = path_comparison_key(old_trimmed);
    if cur_key.starts_with(&old_trimmed_key) && current.len() >= old_trimmed.len() {
        let suffix = &current[old_trimmed.len()..];
        format!("{}{}", new_trimmed, suffix)
    } else {
        current.to_string()
    }
}

/// Relocate an existing scan root in place (preserving favorites, folder IDs,
/// and photo metadata without re-hashing or duplicating the root).
pub fn relocate_scan_root(
    conn: &mut Connection,
    id: i64,
    raw_new_path: &str,
) -> Result<ScanRoot, AppError> {
    let old_path: String = conn
        .query_row(
            "SELECT path FROM scan_roots WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| AppError::NotFound(format!("Scan root {} not found.", id)))?;

    let normalized_new = validate_directory(raw_new_path)?;

    // Ensure the new path does not collide or overlap with any OTHER scan root
    let other_paths: Vec<String> = {
        let mut stmt = conn.prepare("SELECT path FROM scan_roots WHERE id != ?1")?;
        let mapped = stmt.query_map(params![id], |row| row.get::<_, String>(0))?;
        mapped.collect::<Result<Vec<_>, _>>()?
    };
    for existing in &other_paths {
        match compare_paths(&normalized_new, existing) {
            PathRelation::Equal => {
                return Err(AppError::DuplicateRoot(format!(
                    "Folder is already monitored: {}",
                    existing
                )));
            }
            PathRelation::ChildOf => {
                return Err(AppError::NestedRoot(format!(
                    "Folder '{}' is already inside monitored root '{}'.",
                    normalized_new, existing
                )));
            }
            PathRelation::ParentOf => {
                return Err(AppError::NestedRoot(format!(
                    "Folder '{}' contains existing monitored root '{}'. Remove the subfolder first.",
                    normalized_new, existing
                )));
            }
            PathRelation::Disjoint => {}
        }
    }

    let new_label = default_label_for_path(&normalized_new);
    let new_root_type = detect_root_type(&normalized_new);
    let new_root_key = path_comparison_key(&normalized_new);

    let tx = conn.transaction()?;
    tx.execute(
        "UPDATE scan_roots
         SET path = ?1, path_key = ?2, label = ?3, root_type = ?4, last_sync_error = NULL
         WHERE id = ?5",
        params![normalized_new, new_root_key, new_label, new_root_type, id],
    )?;

    let folders: Vec<(i64, String)> = {
        let mut stmt = tx.prepare("SELECT id, path FROM folders WHERE root_id = ?1")?;
        let rows = stmt.query_map(params![id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    for (fid, fpath) in folders {
        let updated = rewrite_path_prefix(&old_path, &normalized_new, &fpath);
        let updated_key = path_comparison_key(&updated);
        let updated_name = default_label_for_path(&updated);
        tx.execute(
            "UPDATE folders SET path = ?1, path_key = ?2, name = ?3 WHERE id = ?4",
            params![updated, updated_key, updated_name, fid],
        )?;
    }

    let photos: Vec<(i64, String)> = {
        let mut stmt = tx.prepare(
            "SELECT p.id, p.path FROM photos p
             JOIN folders f ON f.id = p.folder_id
             WHERE f.root_id = ?1",
        )?;
        let rows = stmt.query_map(params![id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    for (pid, ppath) in photos {
        let updated = rewrite_path_prefix(&old_path, &normalized_new, &ppath);
        let updated_key = path_comparison_key(&updated);
        tx.execute(
            "UPDATE photos SET path = ?1, path_key = ?2 WHERE id = ?3",
            params![updated, updated_key, pid],
        )?;
    }

    let _ = tx.execute(
        "INSERT INTO activity_events (kind, message, source, status)
         VALUES ('root_relocated', ?1, ?2, 'info')",
        params![
            format!("Relocated folder '{}' to '{}'", old_path, normalized_new),
            normalized_new
        ],
    );

    tx.commit()?;
    get_scan_root_by_id(conn, id)
}

fn get_scan_root_by_id(conn: &Connection, id: i64) -> Result<ScanRoot, AppError> {
    let mut stmt = conn.prepare(
        "SELECT
            r.id,
            r.path,
            COALESCE(r.label, ''),
            r.enabled,
            r.added_at,
            COALESCE(COUNT(p.id), 0) AS photo_count,
            COALESCE(SUM(p.size_bytes), 0) AS total_bytes,
            COALESCE(r.root_type, 'folder'),
            COALESCE(r.initial_scan_status, 'pending'),
            r.last_synced_at,
            r.last_sync_attempt_at,
            r.last_sync_error
         FROM scan_roots r
         LEFT JOIN folders f ON f.root_id = r.id
         LEFT JOIN photos p ON p.folder_id = f.id
         WHERE r.id = ?1
         GROUP BY r.id",
    )?;

    stmt.query_row(params![id], |row| {
        let path: String = row.get(1)?;
        let raw_label: String = row.get(2)?;
        let label = if raw_label.trim().is_empty() {
            default_label_for_path(&path)
        } else {
            raw_label
        };
        let available = is_directory_available(&path);
        Ok(ScanRoot {
            id: row.get(0)?,
            path,
            label,
            enabled: row.get::<_, i64>(3)? != 0,
            added_at: row.get(4)?,
            photo_count: row.get(5)?,
            total_bytes: row.get(6)?,
            root_type: row.get(7)?,
            initial_scan_status: row.get(8)?,
            last_synced_at: row.get(9)?,
            last_sync_attempt_at: row.get(10)?,
            last_sync_error: row.get(11)?,
            available,
        })
    })
    .optional()?
    .ok_or_else(|| AppError::NotFound(format!("Scan root {} not found.", id)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static ROOT_TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempEnv {
        dir: PathBuf,
        db: db::Db,
    }

    impl TempEnv {
        fn new(label: &str) -> Self {
            let n = ROOT_TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "picturescan_p1_{}_{}_{}",
                label,
                std::process::id(),
                n
            ));
            std::fs::create_dir_all(&dir).expect("create temp test dir");
            let db = db::open(&dir.join("test.db")).expect("open test db");
            Self { dir, db }
        }

        fn make_subdir(&self, name: &str) -> PathBuf {
            let p = self.dir.join(name);
            std::fs::create_dir_all(&p).expect("create subdir");
            p
        }
    }

    impl Drop for TempEnv {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn p1_root_001_add_valid_directory_and_list() {
        let env = TempEnv::new("add_valid");
        let photos_dir = env.make_subdir("Photos");
        let conn = env.db.conn.lock().unwrap();

        let added = add_scan_root(&conn, &photos_dir.to_string_lossy(), None)
            .expect("adding valid dir should succeed");
        assert_eq!(added.label, "Photos");
        assert!(added.enabled);
        assert!(added.available);
        assert_eq!(added.photo_count, 0);

        let all = list_scan_roots(&conn).expect("list should succeed");
        assert_eq!(all.len(), 1);
        assert_eq!(all[0], added);
    }

    #[test]
    fn p1_root_002_reject_invalid_nonexistent_and_file_paths() {
        let env = TempEnv::new("invalid");
        let conn = env.db.conn.lock().unwrap();

        assert!(matches!(
            add_scan_root(&conn, "   ", None),
            Err(AppError::InvalidPath(_))
        ));

        let missing = env.dir.join("does_not_exist");
        assert!(matches!(
            add_scan_root(&conn, &missing.to_string_lossy(), None),
            Err(AppError::NotFound(_))
        ));

        let file_path = env.dir.join("not_a_dir.txt");
        std::fs::write(&file_path, b"hello").unwrap();
        assert!(matches!(
            add_scan_root(&conn, &file_path.to_string_lossy(), None),
            Err(AppError::NotADirectory(_))
        ));

        assert_eq!(list_scan_roots(&conn).unwrap().len(), 0);
    }

    #[test]
    fn p1_root_003_reject_duplicate_roots_with_casing_and_trailing_slash() {
        let env = TempEnv::new("duplicate");
        let dir = env.make_subdir("Vacation");
        let conn = env.db.conn.lock().unwrap();

        let raw = dir.to_string_lossy().to_string();
        add_scan_root(&conn, &raw, None).expect("first add");

        // Exact duplicate
        assert!(matches!(
            add_scan_root(&conn, &raw, None),
            Err(AppError::DuplicateRoot(_))
        ));

        // Trailing separator (and lowercase variant on case-insensitive Windows)
        #[cfg(windows)]
        let with_slash = format!("{}{}", raw.to_lowercase(), std::path::MAIN_SEPARATOR);
        #[cfg(not(windows))]
        let with_slash = format!("{}{}", raw, std::path::MAIN_SEPARATOR);
        assert!(matches!(
            add_scan_root(&conn, &with_slash, None),
            Err(AppError::DuplicateRoot(_))
        ));

        assert_eq!(list_scan_roots(&conn).unwrap().len(), 1);
    }

    #[test]
    fn p1_root_004_reject_nested_child_and_parent_roots() {
        let env = TempEnv::new("nested");
        let parent = env.make_subdir("Parent");
        let child = env.make_subdir("Parent/Child");
        let conn = env.db.conn.lock().unwrap();

        let root = add_scan_root(&conn, &parent.to_string_lossy(), None).expect("add parent");

        // Adding child inside existing parent -> rejected
        assert!(matches!(
            add_scan_root(&conn, &child.to_string_lossy(), None),
            Err(AppError::NestedRoot(_))
        ));

        // Swap: remove parent, add child, then try adding parent -> rejected
        remove_scan_root(&conn, root.id).unwrap();
        add_scan_root(&conn, &child.to_string_lossy(), None).expect("add child");
        assert!(matches!(
            add_scan_root(&conn, &parent.to_string_lossy(), None),
            Err(AppError::NestedRoot(_))
        ));
    }

    #[test]
    fn p1_root_005_remove_root_cascades_db_and_preserves_disk_files() {
        let env = TempEnv::new("cascade");
        let dir = env.make_subdir("Family");
        let sample_file = dir.join("photo.jpg");
        std::fs::write(&sample_file, b"fake-jpeg-bytes").unwrap();

        let conn = env.db.conn.lock().unwrap();
        let root = add_scan_root(&conn, &dir.to_string_lossy(), None).unwrap();

        // Seed child folder and photo rows linked to this root
        conn.execute(
            "INSERT INTO folders (root_id, path, name, photo_count) VALUES (?1, ?2, 'Family', 1)",
            params![root.id, root.path],
        )
        .unwrap();
        let folder_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO photos (folder_id, path, file_name, size_bytes) VALUES (?1, ?2, 'photo.jpg', 15)",
            params![folder_id, sample_file.to_string_lossy().to_string()],
        )
        .unwrap();

        let before = list_scan_roots(&conn).unwrap();
        assert_eq!(before[0].photo_count, 1);
        assert_eq!(before[0].total_bytes, 15);

        remove_scan_root(&conn, root.id).expect("remove should succeed");

        let stats = db::library_stats(&conn).unwrap();
        assert_eq!(stats.folder_count, 0);
        assert_eq!(stats.photo_count, 0);
        assert_eq!(list_scan_roots(&conn).unwrap().len(), 0);

        // Original disk file must remain untouched
        assert!(
            sample_file.exists(),
            "original photo on disk must never be deleted"
        );
    }

    #[test]
    fn p1_root_006_toggle_root_enabled_persists() {
        let env = TempEnv::new("toggle");
        let dir = env.make_subdir("Archive");
        let conn = env.db.conn.lock().unwrap();

        let root = add_scan_root(&conn, &dir.to_string_lossy(), None).unwrap();
        assert!(root.enabled);

        let disabled = toggle_scan_root(&conn, root.id, false).unwrap();
        assert!(!disabled.enabled);

        let reenabled = toggle_scan_root(&conn, root.id, true).unwrap();
        assert!(reenabled.enabled);

        assert!(matches!(
            toggle_scan_root(&conn, 999_999, false),
            Err(AppError::NotFound(_))
        ));
    }

    #[test]
    fn p1_root_008_disconnected_drive_listed_as_unavailable_without_crash() {
        let env = TempEnv::new("disconnected");
        let conn = env.db.conn.lock().unwrap();

        // Simulate a previously added external drive that is now unmounted
        conn.execute(
            "INSERT INTO scan_roots (path, label, enabled) VALUES (?1, 'External Backup', 1)",
            [r"Z:\__nonexistent_disconnected_drive__"],
        )
        .unwrap();

        let roots = list_scan_roots(&conn).expect("listing should not crash");
        assert_eq!(roots.len(), 1);
        assert!(!roots[0].available);
        assert_eq!(roots[0].label, "External Backup");
    }

    #[test]
    fn p1_root_009_unicode_and_special_character_paths() {
        let env = TempEnv::new("unicode");
        let dir = env.make_subdir("Ảnh_2026 #1 (测试)");
        let conn = env.db.conn.lock().unwrap();

        let added = add_scan_root(&conn, &dir.to_string_lossy(), None)
            .expect("unicode directory should be added");
        assert_eq!(added.label, "Ảnh_2026 #1 (测试)");
        assert!(added.available);

        let listed = list_scan_roots(&conn).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].path, added.path);

        remove_scan_root(&conn, added.id).expect("remove unicode root");
        assert!(list_scan_roots(&conn).unwrap().is_empty());
    }

    #[test]
    fn func_003_and_func_004_list_folders_and_relocate_root() {
        let env = TempEnv::new("relocate_tree");
        let old_dir = env.make_subdir("OldPhotos");
        let new_dir = env.make_subdir("NewPhotos");

        let mut conn = env.db.conn.lock().unwrap();
        let root = add_scan_root(&conn, &old_dir.to_string_lossy(), None).unwrap();

        let root_key = path_comparison_key(&root.path);
        conn.execute(
            "INSERT INTO folders (root_id, parent_id, path, path_key, name, photo_count) VALUES (?1, NULL, ?2, ?3, 'OldPhotos', 0)",
            params![root.id, root.path, root_key],
        )
        .unwrap();
        let root_fid = conn.last_insert_rowid();

        let sub_path = format!("{}\\2026", root.path);
        let sub_key = path_comparison_key(&sub_path);
        conn.execute(
            "INSERT INTO folders (root_id, parent_id, path, path_key, name, photo_count) VALUES (?1, ?2, ?3, ?4, '2026', 1)",
            params![root.id, root_fid, sub_path, sub_key],
        )
        .unwrap();
        let sub_fid = conn.last_insert_rowid();

        let photo_path = format!("{}\\2026\\pic.jpg", root.path);
        let photo_key = path_comparison_key(&photo_path);
        conn.execute(
            "INSERT INTO photos (folder_id, path, path_key, file_name, extension, size_bytes, favorite) VALUES (?1, ?2, ?3, 'pic.jpg', 'jpg', 123, 1)",
            params![sub_fid, photo_path, photo_key],
        )
        .unwrap();

        // FUNC-003: list_folders returns direct child '2026'
        let children = list_folders(&conn, root.id, None).unwrap();
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].name, "2026");
        assert_eq!(children[0].photo_count, 1);

        // FUNC-004: relocate_scan_root updates paths in place & preserves favorite
        let relocated = relocate_scan_root(&mut conn, root.id, &new_dir.to_string_lossy()).unwrap();
        assert_eq!(relocated.id, root.id);
        assert_eq!(relocated.label, "NewPhotos");

        let (updated_photo_path, fav): (String, i64) = conn
            .query_row(
                "SELECT path, favorite FROM photos WHERE file_name = 'pic.jpg'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert!(updated_photo_path.starts_with(&relocated.path));
        assert_eq!(fav, 1);
    }
}
