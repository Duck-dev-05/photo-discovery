//! Local SQLite catalog. Original photo files are never modified; this
//! database only stores metadata discovered by scans.

use crate::error::AppError;
use rusqlite::{Connection, OpenFlags, OptionalExtension, Result, params};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const MAX_READ_POOL_SIZE: usize = 6;

pub struct Db {
    pub conn: Mutex<Connection>,
    pub path: PathBuf,
    read_pool: Mutex<Vec<Connection>>,
}

impl Db {
    /// Execute a read-only query on a pooled `SQLITE_OPEN_READ_ONLY` WAL
    /// connection so concurrent thumbnail/protocol requests and UI reads never
    /// contend on the writer `Mutex<Connection>`.
    pub fn with_read_conn<T, F>(&self, f: F) -> std::result::Result<T, AppError>
    where
        F: FnOnce(&Connection) -> std::result::Result<T, AppError>,
    {
        let conn = {
            let mut pool = self
                .read_pool
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            pool.pop()
        };

        let conn = match conn {
            Some(c) => c,
            None => open_read_only(&self.path)?,
        };

        let res = f(&conn);

        if let Ok(mut pool) = self.read_pool.lock()
            && pool.len() < MAX_READ_POOL_SIZE
        {
            pool.push(conn);
        }

        res
    }

    /// Close all idle read-only connections in the pool (e.g. before `VACUUM`
    /// so SQLite can acquire an exclusive lock cleanly).
    pub fn drain_read_pool(&self) {
        if let Ok(mut pool) = self.read_pool.lock() {
            pool.clear();
        }
    }
}

pub fn open_read_only(path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.execute_batch(
        "PRAGMA busy_timeout = 5000;
         PRAGMA query_only = ON;",
    )?;
    Ok(conn)
}

/// Ordered, append-only migrations. Index + 1 == schema version.
const MIGRATIONS: &[&str] = &[
    r#"
CREATE TABLE scan_roots (
    id          INTEGER PRIMARY KEY,
    path        TEXT NOT NULL UNIQUE,
    label       TEXT,
    enabled     INTEGER NOT NULL DEFAULT 1,
    added_at    INTEGER NOT NULL DEFAULT (unixepoch())
);

CREATE TABLE folders (
    id          INTEGER PRIMARY KEY,
    root_id     INTEGER NOT NULL REFERENCES scan_roots(id) ON DELETE CASCADE,
    parent_id   INTEGER REFERENCES folders(id) ON DELETE CASCADE,
    path        TEXT NOT NULL UNIQUE,
    name        TEXT NOT NULL,
    photo_count INTEGER NOT NULL DEFAULT 0,
    skipped     INTEGER NOT NULL DEFAULT 0,
    skip_reason TEXT,
    scanned_at  INTEGER
);
CREATE INDEX idx_folders_parent ON folders(parent_id);
CREATE INDEX idx_folders_root   ON folders(root_id);

CREATE TABLE photos (
    id            INTEGER PRIMARY KEY,
    folder_id     INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    path          TEXT NOT NULL UNIQUE,
    file_name     TEXT NOT NULL,
    extension     TEXT,
    size_bytes    INTEGER NOT NULL DEFAULT 0,
    width         INTEGER,
    height        INTEGER,
    modified_at   INTEGER,
    taken_at      INTEGER,
    content_hash  TEXT,
    indexed_at    INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX idx_photos_folder ON photos(folder_id);
CREATE INDEX idx_photos_taken  ON photos(taken_at);
CREATE INDEX idx_photos_hash   ON photos(content_hash);

CREATE TABLE scan_sessions (
    id              INTEGER PRIMARY KEY,
    started_at      INTEGER NOT NULL DEFAULT (unixepoch()),
    finished_at     INTEGER,
    status          TEXT NOT NULL DEFAULT 'running'
        CHECK (status IN ('running','completed','cancelled','failed')),
    folders_scanned INTEGER NOT NULL DEFAULT 0,
    photos_found    INTEGER NOT NULL DEFAULT 0,
    error           TEXT
);

CREATE TABLE activity_events (
    id          INTEGER PRIMARY KEY,
    session_id  INTEGER REFERENCES scan_sessions(id) ON DELETE SET NULL,
    kind        TEXT NOT NULL,
    message     TEXT NOT NULL,
    source      TEXT,
    status      TEXT NOT NULL DEFAULT 'info',
    created_at  INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX idx_activity_created ON activity_events(created_at DESC);

CREATE TABLE app_settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
"#,
    r#"
ALTER TABLE folders ADD COLUMN last_seen_session_id INTEGER REFERENCES scan_sessions(id) ON DELETE SET NULL;
ALTER TABLE photos  ADD COLUMN last_seen_session_id INTEGER REFERENCES scan_sessions(id) ON DELETE SET NULL;
CREATE INDEX idx_folders_session ON folders(last_seen_session_id);
CREATE INDEX idx_photos_session  ON photos(last_seen_session_id);
"#,
    r#"
ALTER TABLE photos ADD COLUMN favorite   INTEGER NOT NULL DEFAULT 0;
ALTER TABLE photos ADD COLUMN camera     TEXT;
ALTER TABLE photos ADD COLUMN lens       TEXT;
ALTER TABLE photos ADD COLUMN thumb_path TEXT;
CREATE INDEX idx_photos_favorite  ON photos(favorite);
CREATE INDEX idx_photos_extension ON photos(extension);
CREATE INDEX idx_photos_size      ON photos(size_bytes);
CREATE INDEX idx_photos_name      ON photos(file_name COLLATE NOCASE);
"#,
    r#"
ALTER TABLE scan_roots ADD COLUMN root_type            TEXT NOT NULL DEFAULT 'folder';
ALTER TABLE scan_roots ADD COLUMN initial_scan_status  TEXT NOT NULL DEFAULT 'pending';
ALTER TABLE scan_roots ADD COLUMN last_synced_at       INTEGER;
ALTER TABLE scan_roots ADD COLUMN last_sync_attempt_at INTEGER;
ALTER TABLE scan_roots ADD COLUMN last_sync_error      TEXT;

UPDATE scan_roots
SET initial_scan_status = 'completed',
    last_synced_at = COALESCE(
        (SELECT MAX(scanned_at) FROM folders WHERE folders.root_id = scan_roots.id),
        added_at
    )
WHERE EXISTS (SELECT 1 FROM folders WHERE folders.root_id = scan_roots.id);

ALTER TABLE scan_sessions ADD COLUMN scan_mode           TEXT NOT NULL DEFAULT 'incremental';
ALTER TABLE scan_sessions ADD COLUMN files_examined      INTEGER NOT NULL DEFAULT 0;
ALTER TABLE scan_sessions ADD COLUMN images_inserted     INTEGER NOT NULL DEFAULT 0;
ALTER TABLE scan_sessions ADD COLUMN images_updated      INTEGER NOT NULL DEFAULT 0;
ALTER TABLE scan_sessions ADD COLUMN images_missing      INTEGER NOT NULL DEFAULT 0;
ALTER TABLE scan_sessions ADD COLUMN directories_skipped INTEGER NOT NULL DEFAULT 0;
ALTER TABLE scan_sessions ADD COLUMN error_count         INTEGER NOT NULL DEFAULT 0;
"#,
    r#"
UPDATE photos
SET extension = LOWER(extension)
WHERE extension IS NOT NULL AND extension != LOWER(extension);

CREATE INDEX IF NOT EXISTS idx_photos_sort_date  ON photos(COALESCE(taken_at, modified_at, indexed_at) DESC, id ASC);
CREATE INDEX IF NOT EXISTS idx_photos_size_desc  ON photos(size_bytes DESC, id ASC);
CREATE INDEX IF NOT EXISTS idx_photos_name_id    ON photos(file_name COLLATE NOCASE ASC, id ASC);
CREATE INDEX IF NOT EXISTS idx_photos_hash_mtime ON photos(content_hash, modified_at);

CREATE VIRTUAL TABLE IF NOT EXISTS photos_fts USING fts5(
    file_name,
    path,
    camera,
    content='photos',
    content_rowid='id',
    tokenize='unicode61'
);

CREATE TRIGGER IF NOT EXISTS photos_fts_ai AFTER INSERT ON photos BEGIN
    INSERT INTO photos_fts(rowid, file_name, path, camera)
    VALUES (new.id, new.file_name, new.path, COALESCE(new.camera, ''));
END;

CREATE TRIGGER IF NOT EXISTS photos_fts_ad AFTER DELETE ON photos BEGIN
    INSERT INTO photos_fts(photos_fts, rowid, file_name, path, camera)
    VALUES ('delete', old.id, old.file_name, old.path, COALESCE(old.camera, ''));
END;

CREATE TRIGGER IF NOT EXISTS photos_fts_au AFTER UPDATE OF file_name, path, camera ON photos BEGIN
    INSERT INTO photos_fts(photos_fts, rowid, file_name, path, camera)
    VALUES ('delete', old.id, old.file_name, old.path, COALESCE(old.camera, ''));
    INSERT INTO photos_fts(rowid, file_name, path, camera)
    VALUES (new.id, new.file_name, new.path, COALESCE(new.camera, ''));
END;

INSERT INTO photos_fts(photos_fts) VALUES('rebuild');
"#,
    r#"
ALTER TABLE folders ADD COLUMN path_key TEXT;
ALTER TABLE photos  ADD COLUMN path_key TEXT;

UPDATE folders SET path_key = LOWER(path) WHERE path_key IS NULL;
UPDATE photos  SET path_key = LOWER(path) WHERE path_key IS NULL;

DELETE FROM photos
WHERE id NOT IN (
    SELECT MIN(id) FROM photos GROUP BY path_key
);

DELETE FROM folders
WHERE id NOT IN (
    SELECT MIN(id) FROM folders GROUP BY path_key
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_folders_path_key ON folders(path_key);
CREATE UNIQUE INDEX IF NOT EXISTS idx_photos_path_key  ON photos(path_key);
"#,
    r#"
ALTER TABLE photos ADD COLUMN metadata_status  TEXT NOT NULL DEFAULT 'not_inspected';
ALTER TABLE photos ADD COLUMN editing_software TEXT;
ALTER TABLE photos ADD COLUMN metadata_json    TEXT;
"#,
    r#"
ALTER TABLE scan_roots ADD COLUMN path_key TEXT;
UPDATE scan_roots SET path_key = LOWER(path) WHERE path_key IS NULL;
DELETE FROM scan_roots
WHERE id NOT IN (
    SELECT MIN(id) FROM scan_roots GROUP BY path_key
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_scan_roots_path_key ON scan_roots(path_key);
"#,
    r#"
ALTER TABLE photos ADD COLUMN hdr_status TEXT NOT NULL DEFAULT 'unknown';
UPDATE photos
SET hdr_status = COALESCE(
    CASE
        WHEN metadata_json IS NOT NULL AND json_valid(metadata_json)
            THEN json_extract(metadata_json, '$.hdr.status')
        ELSE NULL
    END,
    'unknown'
);
CREATE INDEX IF NOT EXISTS idx_photos_metadata_status ON photos(metadata_status);
CREATE INDEX IF NOT EXISTS idx_photos_hdr_status      ON photos(hdr_status);
"#,
    r#"
DROP TRIGGER IF EXISTS photos_fts_ai;
DROP TRIGGER IF EXISTS photos_fts_ad;
DROP TRIGGER IF EXISTS photos_fts_au;
DROP TABLE IF EXISTS photos_fts;

CREATE VIRTUAL TABLE photos_fts USING fts5(
    file_name,
    path,
    camera,
    lens,
    editing_software,
    extension,
    hdr_status,
    metadata_status,
    content_hash,
    metadata_json,
    content='photos',
    content_rowid='id',
    tokenize='unicode61'
);

CREATE TRIGGER photos_fts_ai AFTER INSERT ON photos BEGIN
    INSERT INTO photos_fts(
        rowid, file_name, path, camera, lens, editing_software,
        extension, hdr_status, metadata_status, content_hash, metadata_json
    )
    VALUES (
        new.id,
        new.file_name,
        new.path,
        COALESCE(new.camera, ''),
        COALESCE(new.lens, ''),
        COALESCE(new.editing_software, ''),
        COALESCE(new.extension, ''),
        COALESCE(new.hdr_status, ''),
        COALESCE(new.metadata_status, ''),
        COALESCE(new.content_hash, ''),
        COALESCE(new.metadata_json, '')
    );
END;

CREATE TRIGGER photos_fts_ad AFTER DELETE ON photos BEGIN
    INSERT INTO photos_fts(
        photos_fts, rowid, file_name, path, camera, lens, editing_software,
        extension, hdr_status, metadata_status, content_hash, metadata_json
    )
    VALUES (
        'delete',
        old.id,
        old.file_name,
        old.path,
        COALESCE(old.camera, ''),
        COALESCE(old.lens, ''),
        COALESCE(old.editing_software, ''),
        COALESCE(old.extension, ''),
        COALESCE(old.hdr_status, ''),
        COALESCE(old.metadata_status, ''),
        COALESCE(old.content_hash, ''),
        COALESCE(old.metadata_json, '')
    );
END;

CREATE TRIGGER photos_fts_au AFTER UPDATE OF
    file_name, path, camera, lens, editing_software,
    extension, hdr_status, metadata_status, content_hash, metadata_json
ON photos BEGIN
    INSERT INTO photos_fts(
        photos_fts, rowid, file_name, path, camera, lens, editing_software,
        extension, hdr_status, metadata_status, content_hash, metadata_json
    )
    VALUES (
        'delete',
        old.id,
        old.file_name,
        old.path,
        COALESCE(old.camera, ''),
        COALESCE(old.lens, ''),
        COALESCE(old.editing_software, ''),
        COALESCE(old.extension, ''),
        COALESCE(old.hdr_status, ''),
        COALESCE(old.metadata_status, ''),
        COALESCE(old.content_hash, ''),
        COALESCE(old.metadata_json, '')
    );
    INSERT INTO photos_fts(
        rowid, file_name, path, camera, lens, editing_software,
        extension, hdr_status, metadata_status, content_hash, metadata_json
    )
    VALUES (
        new.id,
        new.file_name,
        new.path,
        COALESCE(new.camera, ''),
        COALESCE(new.lens, ''),
        COALESCE(new.editing_software, ''),
        COALESCE(new.extension, ''),
        COALESCE(new.hdr_status, ''),
        COALESCE(new.metadata_status, ''),
        COALESCE(new.content_hash, ''),
        COALESCE(new.metadata_json, '')
    );
END;

INSERT INTO photos_fts(photos_fts) VALUES('rebuild');
"#,
];

fn configure_connection(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA foreign_keys = ON;
         PRAGMA synchronous = NORMAL;
         PRAGMA busy_timeout = 5000;",
    )
}

pub fn open(path: &Path) -> Result<Db> {
    let mut conn = Connection::open(path)?;
    configure_connection(&conn)?;
    migrate(&mut conn)?;
    reconcile_interrupted_sessions(&conn)?;
    Ok(Db {
        conn: Mutex::new(conn),
        path: path.to_path_buf(),
        read_pool: Mutex::new(Vec::with_capacity(MAX_READ_POOL_SIZE)),
    })
}

/// Reconcile any scan sessions left in `'running'` state after an abrupt
/// shutdown or crash, and reset any stale `'in_progress'` roots back to `'pending'`.
/// Never deletes unvisited photos or folders.
pub fn reconcile_interrupted_sessions(conn: &Connection) -> Result<usize> {
    let _ = conn.execute(
        "UPDATE scan_roots
         SET initial_scan_status = 'pending'
         WHERE initial_scan_status = 'in_progress'",
        [],
    );
    conn.execute(
        "UPDATE scan_sessions
         SET status = 'cancelled',
             finished_at = COALESCE(finished_at, unixepoch()),
             error = COALESCE(error, 'Interrupted by unexpected application shutdown')
         WHERE status = 'running'",
        [],
    )
}

fn migrate(conn: &mut Connection) -> Result<()> {
    migrate_with(conn, MIGRATIONS)
}

fn migrate_with(conn: &mut Connection, migrations: &[&str]) -> Result<()> {
    let current: usize = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if current > migrations.len() {
        return Err(rusqlite::Error::InvalidParameterName(format!(
            "database schema version {} is newer than supported version {}",
            current,
            migrations.len()
        )));
    }
    for (i, sql) in migrations.iter().enumerate().skip(current) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.execute_batch(&format!("PRAGMA user_version = {}", i + 1))?;
        tx.commit()?;
    }
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryStats {
    pub photo_count: i64,
    pub folder_count: i64,
    pub total_bytes: i64,
    pub duplicate_count: i64,
    pub recoverable_bytes: i64,
    pub last_scan_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityEvent {
    pub id: i64,
    pub session_id: Option<i64>,
    pub kind: String,
    pub message: String,
    pub source: Option<String>,
    pub status: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanSessionRecord {
    pub id: i64,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    pub duration_sec: Option<i64>,
    pub status: String,
    pub scan_mode: String,
    pub folders_scanned: i64,
    pub photos_found: i64,
    pub files_examined: i64,
    pub images_inserted: i64,
    pub images_updated: i64,
    pub images_missing: i64,
    pub directories_skipped: i64,
    pub error_count: i64,
    pub error: Option<String>,
}

pub fn library_stats(conn: &Connection) -> Result<LibraryStats> {
    let (duplicate_count, recoverable_bytes): (i64, i64) = conn.query_row(
        "SELECT
            COALESCE(SUM(cnt - 1), 0),
            COALESCE(SUM(total_sz - max_sz), 0)
         FROM (
            SELECT COUNT(*) AS cnt, SUM(size_bytes) AS total_sz, MAX(size_bytes) AS max_sz
            FROM photos
            WHERE content_hash IS NOT NULL AND content_hash != '' AND size_bytes > 0
            GROUP BY content_hash
            HAVING COUNT(*) > 1
         )",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;

    Ok(LibraryStats {
        photo_count: conn.query_row("SELECT COUNT(*) FROM photos", [], |r| r.get(0))?,
        folder_count: conn.query_row("SELECT COUNT(*) FROM folders", [], |r| r.get(0))?,
        total_bytes: conn.query_row(
            "SELECT COALESCE(SUM(size_bytes), 0) FROM photos",
            [],
            |r| r.get(0),
        )?,
        duplicate_count,
        recoverable_bytes,
        last_scan_at: conn.query_row(
            "SELECT MAX(finished_at) FROM scan_sessions WHERE status = 'completed'",
            [],
            |r| r.get(0),
        )?,
    })
}

pub fn list_activity_events(conn: &Connection, limit: usize) -> Result<Vec<ActivityEvent>> {
    let mut stmt = conn.prepare(
        "SELECT id, session_id, kind, message, source, status, created_at
         FROM activity_events
         ORDER BY created_at DESC, id DESC
         LIMIT ?1",
    )?;
    let rows = stmt.query_map([limit as i64], |r| {
        Ok(ActivityEvent {
            id: r.get(0)?,
            session_id: r.get(1)?,
            kind: r.get(2)?,
            message: r.get(3)?,
            source: r.get(4)?,
            status: r.get(5)?,
            created_at: r.get(6)?,
        })
    })?;
    rows.collect()
}

pub fn list_scan_sessions(
    conn: &Connection,
    offset: usize,
    limit: usize,
) -> Result<Vec<ScanSessionRecord>> {
    let mut stmt = conn.prepare(
        "SELECT
            id,
            started_at,
            finished_at,
            status,
            COALESCE(scan_mode, 'incremental'),
            COALESCE(folders_scanned, 0),
            COALESCE(photos_found, 0),
            COALESCE(files_examined, 0),
            COALESCE(images_inserted, 0),
            COALESCE(images_updated, 0),
            COALESCE(images_missing, 0),
            COALESCE(directories_skipped, 0),
            COALESCE(error_count, 0),
            error
         FROM scan_sessions
         ORDER BY started_at DESC, id DESC
         LIMIT ?1 OFFSET ?2",
    )?;
    let rows = stmt.query_map(params![limit as i64, offset as i64], |r| {
        let started_at: i64 = r.get(1)?;
        let finished_at: Option<i64> = r.get(2)?;
        let duration_sec = finished_at.map(|fin| (fin - started_at).max(0));
        Ok(ScanSessionRecord {
            id: r.get(0)?,
            started_at,
            finished_at,
            duration_sec,
            status: r.get(3)?,
            scan_mode: r.get(4)?,
            folders_scanned: r.get(5)?,
            photos_found: r.get(6)?,
            files_examined: r.get(7)?,
            images_inserted: r.get(8)?,
            images_updated: r.get(9)?,
            images_missing: r.get(10)?,
            directories_skipped: r.get(11)?,
            error_count: r.get(12)?,
            error: r.get(13)?,
        })
    })?;
    rows.collect()
}

pub fn get_app_setting(conn: &Connection, key: &str) -> Result<Option<String>> {
    conn.query_row(
        "SELECT value FROM app_settings WHERE key = ?1",
        params![key],
        |r| r.get(0),
    )
    .optional()
}

pub fn set_app_setting(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

pub fn get_all_app_settings(conn: &Connection) -> Result<HashMap<String, String>> {
    let mut stmt = conn.prepare("SELECT key, value FROM app_settings")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut map = HashMap::new();
    for row in rows {
        let (k, v) = row?;
        map.insert(k, v);
    }
    Ok(map)
}

pub fn load_custom_exclusions(conn: &Connection) -> Vec<String> {
    let Ok(Some(raw)) = get_app_setting(conn, "custom_exclusions") else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<String>>(&raw).unwrap_or_default()
}

pub fn vacuum_database(conn: &Connection) -> Result<()> {
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM;")
}

pub fn quick_check_database(conn: &Connection) -> Result<bool> {
    let res: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    Ok(res.eq_ignore_ascii_case("ok"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempTestDir(PathBuf);

    impl TempTestDir {
        fn new(label: &str) -> Self {
            let n = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "picturescan_p0_{}_{}_{}",
                label,
                std::process::id(),
                n
            ));
            std::fs::create_dir_all(&dir).expect("create temp test dir");
            Self(dir)
        }

        fn db_path(&self) -> PathBuf {
            self.0.join("test.db")
        }
    }

    impl Drop for TempTestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn p0_db_001_init_sets_pragmas_and_creates_all_tables() {
        let tmp = TempTestDir::new("init");
        let db = open(&tmp.db_path()).expect("db::open should succeed");
        let conn = db.conn.lock().unwrap();

        let journal_mode: String = conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(journal_mode.to_lowercase(), "wal");

        let foreign_keys: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .unwrap();
        assert_eq!(foreign_keys, 1);

        let busy_timeout: i64 = conn
            .query_row("PRAGMA busy_timeout", [], |r| r.get(0))
            .unwrap();
        assert_eq!(busy_timeout, 5000);

        let user_version: usize = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(user_version, MIGRATIONS.len());

        let expected_tables = [
            "scan_roots",
            "folders",
            "photos",
            "scan_sessions",
            "activity_events",
            "app_settings",
        ];
        for table in expected_tables {
            let exists: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    [table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(exists, 1, "missing table: {}", table);
        }
    }

    #[test]
    fn p0_db_002_migrations_are_idempotent_and_reject_downgrade() {
        let tmp = TempTestDir::new("idempotent");
        let path = tmp.db_path();

        {
            let _db1 = open(&path).expect("first open");
        }
        let db2 = open(&path).expect("second open should be idempotent");
        let mut conn = db2.conn.lock().unwrap();

        let version: usize = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, MIGRATIONS.len());

        // Simulate a newer DB schema version and ensure downgrade is rejected
        conn.execute_batch("PRAGMA user_version = 99;").unwrap();
        let err = migrate(&mut conn).expect_err("downgrade must fail");
        assert!(err.to_string().contains("newer than supported"));
    }

    #[test]
    fn p0_db_003_failed_migration_rolls_back_atomically() {
        let tmp = TempTestDir::new("rollback");
        let db = open(&tmp.db_path()).expect("initial open");
        let mut conn = db.conn.lock().unwrap();

        let mut bad_migrations: Vec<&str> = MIGRATIONS.to_vec();
        bad_migrations
            .push("CREATE TABLE partial_table (id INTEGER PRIMARY KEY); THIS IS INVALID SQL;");
        let err = migrate_with(&mut conn, &bad_migrations);
        assert!(err.is_err(), "invalid migration must return Err");

        let version: usize = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            version,
            MIGRATIONS.len(),
            "user_version must remain unchanged on rollback"
        );

        let partial_exists: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'partial_table'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(partial_exists, 0, "partial DDL must be rolled back");
    }

    #[test]
    fn p0_be_001_library_stats_on_empty_db() {
        let tmp = TempTestDir::new("stats");
        let db = open(&tmp.db_path()).expect("open");
        let conn = db.conn.lock().unwrap();

        let stats = library_stats(&conn).expect("library_stats should succeed");
        assert_eq!(stats.photo_count, 0);
        assert_eq!(stats.folder_count, 0);
        assert_eq!(stats.total_bytes, 0);
        assert_eq!(stats.duplicate_count, 0);
        assert_eq!(stats.recoverable_bytes, 0);
        assert_eq!(stats.last_scan_at, None);
    }

    #[test]
    fn p0_be_002_open_on_invalid_path_returns_err_without_panic() {
        let tmp = TempTestDir::new("invalid_path");
        let missing_dir_db = tmp.0.join("nonexistent_subdir").join("test.db");

        let result = open(&missing_dir_db);
        assert!(
            result.is_err(),
            "opening DB in missing directory must return Err"
        );
    }

    #[test]
    fn perf_002_read_pool_works_while_writer_locked() {
        let tmp = TempTestDir::new("read_pool");
        let db = std::sync::Arc::new(open(&tmp.db_path()).expect("open"));

        // Hold the writer mutex on the main thread
        let _writer_guard = db.conn.lock().unwrap();

        // Spawn parallel readers that MUST succeed without blocking on writer mutex
        let mut handles = Vec::new();
        for _ in 0..4 {
            let db_clone = std::sync::Arc::clone(&db);
            handles.push(std::thread::spawn(move || {
                db_clone
                    .with_read_conn(|conn| library_stats(conn).map_err(AppError::from))
                    .expect("read pool query should succeed while writer mutex is held")
                    .photo_count
            }));
        }

        for h in handles {
            assert_eq!(h.join().unwrap(), 0);
        }
    }

    #[test]
    fn func_005_app_settings_roundtrip_and_vacuum() {
        let tmp = TempTestDir::new("settings");
        let db = open(&tmp.db_path()).expect("open");
        let conn = db.conn.lock().unwrap();

        set_app_setting(&conn, "custom_exclusions", r#"["Cache","Temp"]"#).unwrap();
        set_app_setting(
            &conn,
            "device_profile",
            r#"{"id":"abc","displayName":"Studio"}"#,
        )
        .unwrap();

        assert_eq!(load_custom_exclusions(&conn), vec!["Cache", "Temp"]);
        let all = get_all_app_settings(&conn).unwrap();
        assert_eq!(all.len(), 2);
        assert!(all.get("device_profile").unwrap().contains("Studio"));

        vacuum_database(&conn).expect("vacuum should succeed");
    }
}
