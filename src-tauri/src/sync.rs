//! Centralized automatic initial scan & incremental synchronization manager.
//!
//! Architecture:
//! - Layer A: Real-time recursive filesystem monitoring via `notify` (Windows
//!   `ReadDirectoryChangesW`), treated strictly as hints with event debouncing.
//! - Layer B: Periodic incremental verification to catch missed events,
//!   watcher overflows, and reconnected drives.
//! - Layer C: Non-blocking startup recovery restoring watchers and verifying
//!   changes made while the application was closed.
//!
//! All actual discovery and indexing is delegated to the shared Scanner Engine
//! (`scanner::run_scan_blocking_with_mode`) and `ScanCoordinator`.

use crate::roots::{PathRelation, compare_paths, normalize_path_str, path_comparison_key};
use crate::scanner::{
    ScanCoordinator, ScanEventSink, ScanMode, ScanScope, is_supported_photo_extension,
    run_scan_blocking_with_scope,
};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

fn lock_or_recover<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct SyncConfig {
    pub debounce_duration: Duration,
    pub periodic_interval: Duration,
    pub retry_backoff: Duration,
    pub max_queue_size: usize,
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self {
            debounce_duration: Duration::from_millis(1500),
            periodic_interval: Duration::from_secs(300),
            retry_backoff: Duration::from_secs(15),
            max_queue_size: 256,
        }
    }
}

const MAX_RETRY_ATTEMPTS: u32 = 3;
const MAX_DIRTY_PATHS_PER_ROOT: usize = 64;
const HEALTHY_WATCHER_FALLBACK_TICKS: u32 = 6;

#[derive(Debug, Clone)]
struct PendingEntry {
    mode: ScanMode,
    due_at: Instant,
    last_event_at: Instant,
    /// `None` means full-root traversal is required; `Some(paths)` holds bounded,
    /// deduplicated dirty paths for Targeted Quick Scan.
    dirty_paths: Option<Vec<PathBuf>>,
}

#[derive(Default)]
struct SyncQueueState {
    pending: HashMap<i64, PendingEntry>,
    retry_attempts: HashMap<i64, u32>,
    full_rescan_needed: bool,
    watcher_needs_refresh: bool,
    custom_exclusions: Vec<String>,
}

fn merge_dirty_path(slot: &mut Option<Vec<PathBuf>>, candidate: PathBuf) {
    let Some(list) = slot.as_mut() else {
        return;
    };
    let Ok(cand_norm) = normalize_path_str(&candidate.to_string_lossy()) else {
        *slot = None;
        return;
    };
    for existing in list.iter() {
        if let Ok(ex_norm) = normalize_path_str(&existing.to_string_lossy())
            && matches!(
                compare_paths(&cand_norm, &ex_norm),
                PathRelation::Equal | PathRelation::ChildOf
            )
        {
            return;
        }
    }
    list.retain(|existing| {
        normalize_path_str(&existing.to_string_lossy())
            .map(|ex_norm| compare_paths(&cand_norm, &ex_norm) != PathRelation::ParentOf)
            .unwrap_or(true)
    });
    if list.len() >= MAX_DIRTY_PATHS_PER_ROOT {
        // Bounded dirty-path queue overflow: fall back safely to full-root Quick Scan.
        *slot = None;
    } else {
        list.push(PathBuf::from(cand_norm));
    }
}

struct WatchedRootInfo {
    id: i64,
    path: PathBuf,
    key: String,
    initial_scan_status: String,
}

pub struct SyncManager {
    db_path: PathBuf,
    thumb_cache_dir: Mutex<Option<PathBuf>>,
    coordinator: Arc<ScanCoordinator>,
    sink: Arc<dyn ScanEventSink>,
    config: SyncConfig,
    state: Arc<(Mutex<SyncQueueState>, Condvar)>,
    watched_roots: Arc<Mutex<Vec<WatchedRootInfo>>>,
    watcher: Mutex<Option<RecommendedWatcher>>,
    shutdown: Arc<AtomicBool>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl SyncManager {
    pub fn new(
        db_path: PathBuf,
        coordinator: Arc<ScanCoordinator>,
        sink: Arc<dyn ScanEventSink>,
        config: SyncConfig,
    ) -> Arc<Self> {
        // FUNC-005 & 2.2.3: Load persisted custom exclusions via open_read_only
        // (with busy_timeout + query_only) so Layer C startup recovery respects exclusions.
        let initial_exclusions = crate::db::open_read_only(&db_path)
            .ok()
            .map(|c| crate::db::load_custom_exclusions(&c))
            .unwrap_or_default();

        Arc::new(Self {
            db_path,
            thumb_cache_dir: Mutex::new(None),
            coordinator,
            sink,
            config,
            state: Arc::new((
                Mutex::new(SyncQueueState {
                    custom_exclusions: initial_exclusions,
                    ..SyncQueueState::default()
                }),
                Condvar::new(),
            )),
            watched_roots: Arc::new(Mutex::new(Vec::new())),
            watcher: Mutex::new(None),
            shutdown: Arc::new(AtomicBool::new(false)),
            worker: Mutex::new(None),
        })
    }

    pub fn set_thumb_cache_dir(&self, dir: PathBuf) {
        if let Ok(mut guard) = self.thumb_cache_dir.lock() {
            *guard = Some(dir);
        }
    }

    /// Enqueue multiple roots at once (used for mixed new + existing drive scans).
    pub fn enqueue_roots(&self, root_ids: &[i64], mode: ScanMode, immediate: bool) {
        for &id in root_ids {
            self.enqueue_root(id, mode, immediate);
        }
    }

    /// Start the background synchronization scheduler and restore watchers
    /// without blocking the caller (Layer C startup recovery).
    pub fn start(self: &Arc<Self>) {
        let mut worker_guard = lock_or_recover(&self.worker);
        if worker_guard.is_some() {
            return;
        }
        self.shutdown.store(false, Ordering::SeqCst);

        let manager = Arc::clone(self);
        let handle = std::thread::Builder::new()
            .name("picturescan-sync".into())
            .spawn(move || {
                manager.run_scheduler_loop();
            })
            .expect("spawn sync scheduler thread");

        *worker_guard = Some(handle);
    }

    /// Shut down the background scheduler and release filesystem watchers.
    pub fn shutdown(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
        {
            let (_, cvar) = &*self.state;
            cvar.notify_all();
        }
        // Drop watcher before joining thread
        if let Ok(mut w) = self.watcher.lock() {
            *w = None;
        }
        if let Ok(mut guard) = self.worker.lock()
            && let Some(handle) = guard.take()
        {
            let _ = handle.join();
        }
    }

    /// Update custom folder exclusions used by automatic background scans.
    pub fn set_custom_exclusions(&self, exclusions: Vec<String>) {
        let (lock, _) = &*self.state;
        let mut st = lock_or_recover(lock);
        st.custom_exclusions = exclusions;
    }

    /// Enqueue an immediate initial scan for a newly registered root and refresh watchers.
    pub fn notify_root_added(&self, root_id: i64) {
        self.enqueue_root(root_id, ScanMode::Initial, true);
        self.request_watcher_refresh();
    }

    /// Refresh watchers after a root is enabled, disabled, or removed.
    pub fn notify_roots_changed(&self, re_enabled_root_id: Option<i64>) {
        if let Some(id) = re_enabled_root_id {
            self.enqueue_root(id, ScanMode::Quick, true);
        }
        self.request_watcher_refresh();
    }

    /// Coalesce pending watcher jobs after a manual scan completes cleanly:
    /// removes stale queued entries observed *before* the manual scan began,
    /// while strictly preserving any watcher events that arrived *during* the scan.
    pub fn notify_manual_scan_finished(&self, root_ids: Option<&[i64]>, started_at: Instant) {
        let (lock, _) = &*self.state;
        let mut st = lock_or_recover(lock);
        st.pending.retain(|&id, entry| {
            let covered = root_ids.map(|ids| ids.contains(&id)).unwrap_or(true);
            if !covered {
                return true;
            }
            // Keep events observed at or after the manual scan started
            entry.last_event_at >= started_at
        });
        match root_ids {
            Some(ids) => {
                for id in ids {
                    st.retry_attempts.remove(id);
                }
            }
            None => st.retry_attempts.clear(),
        }
    }

    /// Enqueue a root for initial or quick full-root synchronization.
    /// Repeated requests for the same root are deduplicated and coalesced.
    pub fn enqueue_root(&self, root_id: i64, mode: ScanMode, immediate: bool) {
        let (lock, cvar) = &*self.state;
        let mut st = lock_or_recover(lock);
        let now = Instant::now();
        let due_at = if immediate {
            now
        } else {
            now + self.config.debounce_duration
        };

        if let Some(existing) = st.pending.get_mut(&root_id) {
            if mode == ScanMode::Initial {
                existing.mode = ScanMode::Initial;
            }
            existing.dirty_paths = None; // Explicit full-root request overrides targeted paths
            existing.last_event_at = now;
            if immediate {
                existing.due_at = now;
            } else if existing.mode != ScanMode::Initial {
                // Slide debounce window for bursty filesystem notifications
                existing.due_at = due_at;
            }
        } else if st.pending.len() >= self.config.max_queue_size {
            // Bounded queue overflow protection: trigger safe full Quick Scan check
            st.full_rescan_needed = true;
        } else {
            st.pending.insert(
                root_id,
                PendingEntry {
                    mode,
                    due_at,
                    last_event_at: now,
                    dirty_paths: None,
                },
            );
        }
        cvar.notify_all();
    }

    pub fn request_watcher_refresh(&self) {
        let (lock, cvar) = &*self.state;
        let mut st = lock_or_recover(lock);
        st.watcher_needs_refresh = true;
        cvar.notify_all();
    }

    /// Number of currently queued synchronization requests (for diagnostics/tests).
    #[cfg(test)]
    pub fn pending_count(&self) -> usize {
        let (lock, _) = &*self.state;
        lock_or_recover(lock).pending.len()
    }

    /// Number of currently active watched roots (for diagnostics/tests).
    #[cfg(test)]
    pub fn watched_count(&self) -> usize {
        lock_or_recover(&self.watched_roots).len()
    }

    fn run_scheduler_loop(self: Arc<Self>) {
        // Layer C: Startup recovery — load enabled roots, attach watchers,
        // and schedule non-blocking background verification.
        self.refresh_watchers_and_schedule_startup(true);

        let mut last_periodic = Instant::now();
        let mut periodic_ticks: u32 = 0;

        loop {
            if self.shutdown.load(Ordering::SeqCst) {
                break;
            }

            // Check if watcher refresh or periodic verification is due
            let need_refresh = {
                let (lock, _) = &*self.state;
                let mut st = lock_or_recover(lock);
                let flag = st.watcher_needs_refresh;
                st.watcher_needs_refresh = false;
                flag
            };
            if need_refresh {
                self.refresh_watchers_and_schedule_startup(false);
            }

            if last_periodic.elapsed() >= self.config.periodic_interval {
                periodic_ticks = periodic_ticks.wrapping_add(1);
                let include_healthy_fallback =
                    periodic_ticks.is_multiple_of(HEALTHY_WATCHER_FALLBACK_TICKS);
                self.run_periodic_verification_check(include_healthy_fallback);
                last_periodic = Instant::now();
            }

            // Pick the next due synchronization batch
            let next_job = self.pop_due_job();
            match next_job {
                Some((root_ids, mode, scope, exclusions)) => {
                    if self.coordinator.try_acquire().is_ok() {
                        let thumb_dir = self.thumb_cache_dir.lock().ok().and_then(|g| g.clone());
                        let res = run_scan_blocking_with_scope(
                            self.db_path.clone(),
                            Arc::clone(&self.coordinator),
                            Arc::clone(&self.sink),
                            Some(root_ids.clone()),
                            exclusions,
                            mode,
                            scope,
                            thumb_dir,
                        );
                        match res {
                            Ok(snap) if snap.state == "completed" => {
                                let (lock, _) = &*self.state;
                                let mut st = lock_or_recover(lock);
                                for id in &root_ids {
                                    st.retry_attempts.remove(id);
                                }
                            }
                            Err(_) => {
                                // Recoverable failure: schedule retry with persistent backoff
                                self.requeue_with_backoff(&root_ids, mode);
                            }
                            Ok(_) => {}
                        }
                    } else {
                        // A manual scan is active; re-queue preserving scope and wait briefly
                        self.requeue_soon(&root_ids, mode, scope, Duration::from_millis(500));
                    }
                    continue;
                }
                None => {
                    // Wait until next pending item is due, periodic check is due, or notified
                    let wait_dur = self.compute_next_wait(last_periodic);
                    let (lock, cvar) = &*self.state;
                    let guard = lock_or_recover(lock);
                    if !self.shutdown.load(Ordering::SeqCst)
                        && !guard.watcher_needs_refresh
                        && !guard.full_rescan_needed
                    {
                        let _ = cvar.wait_timeout(guard, wait_dur);
                    }
                }
            }
        }
    }

    fn compute_next_wait(&self, last_periodic: Instant) -> Duration {
        let now = Instant::now();
        let periodic_remaining = self
            .config
            .periodic_interval
            .saturating_sub(last_periodic.elapsed());

        let (lock, _) = &*self.state;
        let st = lock_or_recover(lock);
        let soonest_pending = st
            .pending
            .values()
            .map(|e| e.due_at.saturating_duration_since(now))
            .min();

        let target = match soonest_pending {
            Some(d) => d.min(periodic_remaining),
            None => periodic_remaining,
        };
        target.clamp(Duration::from_millis(50), Duration::from_secs(5))
    }

    fn pop_due_job(&self) -> Option<(Vec<i64>, ScanMode, ScanScope, Vec<String>)> {
        let now = Instant::now();
        let (lock, _) = &*self.state;
        let mut st = lock_or_recover(lock);

        if st.full_rescan_needed {
            st.full_rescan_needed = false;
            st.pending.clear();
            let all_ids: Vec<i64> = lock_or_recover(&self.watched_roots)
                .iter()
                .map(|r| r.id)
                .collect();
            if !all_ids.is_empty() {
                return Some((
                    all_ids,
                    ScanMode::Quick,
                    ScanScope::FullRoot,
                    st.custom_exclusions.clone(),
                ));
            }
        }

        // Prioritize Initial scans that are due (always FullRoot)
        let due_initial: Vec<i64> = st
            .pending
            .iter()
            .filter(|(_, e)| e.mode == ScanMode::Initial && e.due_at <= now)
            .map(|(&id, _)| id)
            .collect();
        if !due_initial.is_empty() {
            for id in &due_initial {
                st.pending.remove(id);
            }
            return Some((
                due_initial,
                ScanMode::Initial,
                ScanScope::FullRoot,
                st.custom_exclusions.clone(),
            ));
        }

        // Batch due Quick/Incremental roots, separating FullRoot from TargetedPaths
        let due_ids: Vec<i64> = st
            .pending
            .iter()
            .filter(|(_, e)| e.due_at <= now)
            .map(|(&id, _)| id)
            .collect();
        if !due_ids.is_empty() {
            let mut targeted_map: HashMap<i64, Vec<PathBuf>> = HashMap::new();
            let mut any_full = false;
            for id in &due_ids {
                if let Some(entry) = st.pending.remove(id) {
                    match entry.dirty_paths {
                        Some(paths) if !paths.is_empty() => {
                            targeted_map.insert(*id, paths);
                        }
                        _ => {
                            any_full = true;
                        }
                    }
                }
            }
            let scope = if any_full || targeted_map.is_empty() {
                ScanScope::FullRoot
            } else {
                ScanScope::TargetedPaths(targeted_map)
            };
            return Some((
                due_ids,
                ScanMode::Quick,
                scope,
                st.custom_exclusions.clone(),
            ));
        }

        None
    }

    fn requeue_soon(&self, root_ids: &[i64], mode: ScanMode, scope: ScanScope, delay: Duration) {
        let (lock, _) = &*self.state;
        let mut st = lock_or_recover(lock);
        let now = Instant::now();
        let due = now + delay;
        let mut targeted_map = match scope {
            ScanScope::TargetedPaths(m) => Some(m),
            ScanScope::FullRoot => None,
        };
        for &id in root_ids {
            let dirty = targeted_map.as_mut().and_then(|m| m.remove(&id));
            if let Some(existing) = st.pending.get_mut(&id) {
                if mode == ScanMode::Initial {
                    existing.mode = ScanMode::Initial;
                }
                match dirty {
                    Some(paths) => {
                        for p in paths {
                            merge_dirty_path(&mut existing.dirty_paths, p);
                        }
                    }
                    None => existing.dirty_paths = None,
                }
            } else {
                st.pending.insert(
                    id,
                    PendingEntry {
                        mode,
                        due_at: due,
                        last_event_at: now,
                        dirty_paths: dirty,
                    },
                );
            }
        }
    }

    fn requeue_with_backoff(&self, root_ids: &[i64], mode: ScanMode) {
        let (lock, _) = &*self.state;
        let mut st = lock_or_recover(lock);
        let now = Instant::now();
        for &id in root_ids {
            let attempts = {
                let count = st.retry_attempts.entry(id).or_insert(0);
                *count = count.saturating_add(1);
                *count
            };
            if attempts <= MAX_RETRY_ATTEMPTS {
                let factor = 1u32 << (attempts - 1).min(3);
                let due = now + self.config.retry_backoff * factor;
                st.pending.insert(
                    id,
                    PendingEntry {
                        mode,
                        due_at: due,
                        last_event_at: now,
                        dirty_paths: None,
                    },
                );
            } else {
                // Stop tight retries; periodic verification will catch it when drive returns
                st.pending.remove(&id);
            }
        }
    }

    fn load_enabled_root_infos(&self) -> Vec<WatchedRootInfo> {
        let Ok(conn) = crate::db::open_read_only(&self.db_path) else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, path, COALESCE(initial_scan_status, 'pending')
             FROM scan_roots
             WHERE enabled = 1
             ORDER BY id ASC",
        ) else {
            return Vec::new();
        };

        let Ok(rows) = stmt.query_map([], |r| {
            let id: i64 = r.get(0)?;
            let path_str: String = r.get(1)?;
            let status: String = r.get(2)?;
            Ok((id, path_str, status))
        }) else {
            return Vec::new();
        };

        let mut infos = Vec::new();
        for row in rows.flatten() {
            let (id, path_str, initial_scan_status) = row;
            let p = PathBuf::from(&path_str);
            if p.is_dir() && std::fs::read_dir(&p).is_ok() {
                infos.push(WatchedRootInfo {
                    id,
                    key: path_comparison_key(&path_str),
                    path: p,
                    initial_scan_status,
                });
            }
        }
        infos
    }

    fn refresh_watchers_and_schedule_startup(&self, schedule_startup_verify: bool) {
        let available_roots = self.load_enabled_root_infos();

        // Rebuild notify watcher cleanly for the exact set of available enabled roots
        let state_ref = Arc::clone(&self.state);
        let watched_ref = Arc::clone(&self.watched_roots);
        let debounce = self.config.debounce_duration;
        let max_queue = self.config.max_queue_size;

        let watcher_res = notify::recommended_watcher(move |res: notify::Result<Event>| {
            handle_notify_event(res, &state_ref, &watched_ref, debounce, max_queue);
        });

        let mut active_watched = Vec::new();
        if let Ok(mut new_watcher) = watcher_res {
            for info in &available_roots {
                if new_watcher
                    .watch(&info.path, RecursiveMode::Recursive)
                    .is_ok()
                {
                    active_watched.push(WatchedRootInfo {
                        id: info.id,
                        path: info.path.clone(),
                        key: info.key.clone(),
                        initial_scan_status: info.initial_scan_status.clone(),
                    });
                }
            }
            if let Ok(mut guard) = self.watcher.lock() {
                *guard = Some(new_watcher);
            }
        }

        {
            let mut wr = lock_or_recover(&self.watched_roots);
            *wr = active_watched;
        }

        if schedule_startup_verify {
            for info in &available_roots {
                let mode = if info.initial_scan_status == "pending"
                    || info.initial_scan_status == "in_progress"
                    || info.initial_scan_status == "failed"
                {
                    ScanMode::Initial
                } else {
                    ScanMode::Quick
                };
                self.enqueue_root(info.id, mode, false);
            }
        }
    }

    /// Layer B: Periodic check to detect reconnected drives, restore dropped
    /// watchers, and run fallback verification only when needed (avoiding
    /// unnecessary full-root walks every 5 minutes when watchers are healthy).
    fn run_periodic_verification_check(&self, include_healthy_fallback: bool) {
        let prev_ids: HashSet<i64> = lock_or_recover(&self.watched_roots)
            .iter()
            .map(|r| r.id)
            .collect();

        self.refresh_watchers_and_schedule_startup(false);

        let watched_now: HashSet<i64> = lock_or_recover(&self.watched_roots)
            .iter()
            .map(|r| r.id)
            .collect();
        let current_roots = self.load_enabled_root_infos();
        for info in &current_roots {
            let newly_available = !prev_ids.contains(&info.id);
            let watcher_unhealthy = !watched_now.contains(&info.id);
            let needs_initial = info.initial_scan_status == "pending"
                || info.initial_scan_status == "in_progress"
                || info.initial_scan_status == "failed";
            if needs_initial {
                self.enqueue_root(info.id, ScanMode::Initial, true);
            } else if newly_available || watcher_unhealthy {
                self.enqueue_root(info.id, ScanMode::Quick, true);
            } else if include_healthy_fallback {
                self.enqueue_root(info.id, ScanMode::Quick, false);
            }
        }
    }
}

impl Drop for SyncManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn event_is_relevant(event: &Event) -> bool {
    if event.need_rescan() {
        return true;
    }
    match event.kind {
        EventKind::Access(_) => false,
        EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_) | EventKind::Any => {
            if event.paths.is_empty() {
                return true;
            }
            event.paths.iter().any(|p| {
                // Accept supported photo files, directories, or deleted/renamed paths
                // (deleted paths no longer exist on disk, so check extension or no-ext dir)
                is_supported_photo_extension(p) || p.is_dir() || p.extension().is_none()
            })
        }
        EventKind::Other => false,
    }
}

fn find_owning_root_id(path: &Path, roots: &[WatchedRootInfo]) -> Option<i64> {
    let norm = normalize_path_str(&path.to_string_lossy()).ok()?;
    let key = path_comparison_key(&norm);
    let sep = std::path::MAIN_SEPARATOR;

    roots
        .iter()
        .find(|r| {
            if key == r.key {
                return true;
            }
            let prefix = if r.key.ends_with(sep) {
                r.key.clone()
            } else {
                format!("{}{}", r.key, sep)
            };
            key.starts_with(&prefix)
        })
        .map(|r| r.id)
}

fn handle_notify_event(
    res: notify::Result<Event>,
    state: &Arc<(Mutex<SyncQueueState>, Condvar)>,
    watched_roots: &Arc<Mutex<Vec<WatchedRootInfo>>>,
    debounce: Duration,
    max_queue: usize,
) {
    let (lock, cvar) = &**state;

    match res {
        Ok(event) => {
            if !event_is_relevant(&event) {
                return;
            }
            if event.need_rescan() {
                let mut st = lock_or_recover(lock);
                st.full_rescan_needed = true;
                cvar.notify_all();
                return;
            }

            let roots = lock_or_recover(watched_roots);
            let mut matched: HashMap<i64, Vec<PathBuf>> = HashMap::new();
            for p in &event.paths {
                if let Some(id) = find_owning_root_id(p, &roots) {
                    matched.entry(id).or_default().push(p.clone());
                }
            }
            drop(roots);

            if matched.is_empty() {
                return;
            }

            let mut st = lock_or_recover(lock);
            let now = Instant::now();
            let due = now + debounce;
            for (id, paths) in matched {
                if let Some(existing) = st.pending.get_mut(&id) {
                    existing.last_event_at = now;
                    for p in paths {
                        merge_dirty_path(&mut existing.dirty_paths, p);
                    }
                    if existing.mode != ScanMode::Initial {
                        existing.due_at = due;
                    }
                } else if st.pending.len() >= max_queue {
                    st.full_rescan_needed = true;
                } else {
                    let mut dirty = Some(Vec::new());
                    for p in paths {
                        merge_dirty_path(&mut dirty, p);
                    }
                    st.pending.insert(
                        id,
                        PendingEntry {
                            mode: ScanMode::Quick,
                            due_at: due,
                            last_event_at: now,
                            dirty_paths: dirty,
                        },
                    );
                }
            }
            cvar.notify_all();
        }
        Err(_) => {
            // Watcher error / dropped notification: schedule safe incremental verification
            let mut st = lock_or_recover(lock);
            st.full_rescan_needed = true;
            cvar.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{self, Db};
    use crate::roots;
    use crate::scanner::NoopEventSink;
    use crate::scanner::run_scan_blocking_with_mode;
    use std::sync::atomic::AtomicU64;

    static SYNC_TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempSyncEnv {
        dir: PathBuf,
        db_path: PathBuf,
        db: Db,
    }

    impl TempSyncEnv {
        fn new(label: &str) -> Self {
            let n = SYNC_TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "picturescan_sync_{}_{}_{}",
                label,
                std::process::id(),
                n
            ));
            std::fs::create_dir_all(&dir).expect("create temp sync dir");
            let db_path = dir.join("test.db");
            let db = db::open(&db_path).expect("open test db");
            Self { dir, db_path, db }
        }

        fn make_dir(&self, name: &str) -> PathBuf {
            let p = self.dir.join(name);
            std::fs::create_dir_all(&p).unwrap();
            p
        }

        fn write_photo(&self, dir: &Path, rel: &str, bytes: &[u8]) -> PathBuf {
            let full = dir.join(rel);
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(&full, bytes).unwrap();
            full
        }

        fn add_root(&self, dir: &Path) -> roots::ScanRoot {
            let conn = self.db.conn.lock().unwrap();
            roots::add_scan_root(&conn, &dir.to_string_lossy(), None).unwrap()
        }

        fn photo_count(&self) -> i64 {
            let conn = self.db.conn.lock().unwrap();
            db::library_stats(&conn).unwrap().photo_count
        }

        fn wait_until<F: Fn() -> bool>(&self, timeout: Duration, cond: F) -> bool {
            let start = Instant::now();
            while start.elapsed() < timeout {
                if cond() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            cond()
        }

        fn fast_config(&self) -> SyncConfig {
            SyncConfig {
                debounce_duration: Duration::from_millis(120),
                periodic_interval: Duration::from_secs(60),
                retry_backoff: Duration::from_millis(200),
                max_queue_size: 64,
            }
        }
    }

    impl Drop for TempSyncEnv {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn p2_sync_001_auto_initial_scan_on_root_added() {
        let env = TempSyncEnv::new("auto_initial");
        let photos_dir = env.make_dir("Photos");
        env.write_photo(&photos_dir, "one.jpg", b"photo-one");
        env.write_photo(&photos_dir, "nested/two.png", b"photo-two");
        env.write_photo(&photos_dir, "ignore.txt", b"not-a-photo");

        let coord = Arc::new(ScanCoordinator::new());
        let sync = SyncManager::new(
            env.db_path.clone(),
            coord,
            Arc::new(NoopEventSink),
            env.fast_config(),
        );
        sync.start();

        let root = env.add_root(&photos_dir);
        assert_eq!(root.initial_scan_status, "pending");

        // Trigger automatic initial scan exactly as add_scan_root command does
        sync.notify_root_added(root.id);

        assert!(
            env.wait_until(Duration::from_secs(5), || env.photo_count() == 2),
            "initial automatic scan should index 2 photos"
        );

        let listed = {
            let conn = env.db.conn.lock().unwrap();
            roots::list_scan_roots(&conn).unwrap()
        };
        assert_eq!(listed[0].initial_scan_status, "completed");
        assert!(listed[0].last_synced_at.is_some());

        sync.shutdown();
    }

    #[test]
    fn p2_sync_002_watcher_detects_new_modified_deleted_and_renamed_files() {
        let env = TempSyncEnv::new("watcher_live");
        let dir = env.make_dir("Watched");
        let p_mod = env.write_photo(&dir, "keep_and_mod.jpg", b"v1");
        let p_del = env.write_photo(&dir, "delete_me.jpg", b"del");
        let p_ren = env.write_photo(&dir, "old_name.jpg", b"ren");

        let root = env.add_root(&dir);
        let coord = Arc::new(ScanCoordinator::new());
        let sync = SyncManager::new(
            env.db_path.clone(),
            coord,
            Arc::new(NoopEventSink),
            env.fast_config(),
        );
        sync.start();

        // Wait for startup initial scan to finish
        assert!(
            env.wait_until(Duration::from_secs(5), || env.photo_count() == 3
                && sync.watched_count() == 1),
            "startup scan & watcher should complete"
        );

        // 1. Create a new photo -> watcher detects it automatically
        env.write_photo(&dir, "brand_new.jpg", b"new-photo");
        assert!(
            env.wait_until(Duration::from_secs(5), || env.photo_count() == 4),
            "watcher should detect newly created photo"
        );

        // 2. Modify, rename, and delete existing photos -> watcher reconciles
        std::fs::write(&p_mod, b"version-2-modified-bytes").unwrap();
        std::fs::rename(&p_ren, dir.join("renamed_photo.jpg")).unwrap();
        std::fs::remove_file(&p_del).unwrap();

        assert!(
            env.wait_until(Duration::from_secs(5), || {
                let conn = env.db.conn.lock().unwrap();
                let count = db::library_stats(&conn).unwrap().photo_count;
                let has_renamed: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM photos WHERE file_name = 'renamed_photo.jpg'",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap();
                let mod_size: Option<i64> = conn
                    .query_row(
                        "SELECT size_bytes FROM photos WHERE file_name = 'keep_and_mod.jpg'",
                        [],
                        |r| r.get(0),
                    )
                    .ok();
                count == 3
                    && has_renamed == 1
                    && mod_size == Some(b"version-2-modified-bytes".len() as i64)
            }),
            "watcher should reconcile modify, rename, and delete"
        );

        let _ = root;
        sync.shutdown();
    }

    #[test]
    fn p2_sync_003_event_burst_debounced_into_bounded_sync() {
        let env = TempSyncEnv::new("burst");
        let dir = env.make_dir("BurstDir");
        let root = env.add_root(&dir);

        let coord = Arc::new(ScanCoordinator::new());
        let sync = SyncManager::new(
            env.db_path.clone(),
            coord,
            Arc::new(NoopEventSink),
            env.fast_config(),
        );
        sync.start();

        assert!(env.wait_until(Duration::from_secs(5), || sync.watched_count() == 1));

        // Rapidly create 25 photos in a tight burst
        for i in 0..25 {
            env.write_photo(
                &dir,
                &format!("burst_{:02}.jpg", i),
                format!("b{}", i).as_bytes(),
            );
        }

        assert!(
            env.wait_until(Duration::from_secs(6), || env.photo_count() == 25),
            "all 25 burst photos should be indexed cleanly"
        );

        let _ = root;
        sync.shutdown();
    }

    #[test]
    fn p2_sync_004_startup_recovery_detects_changes_made_while_closed() {
        let env = TempSyncEnv::new("closed_changes");
        let dir = env.make_dir("OfflineChanges");
        env.write_photo(&dir, "before.jpg", b"before");
        let root = env.add_root(&dir);

        // First run: index initial state, then shut down (simulating app close)
        {
            let coord = Arc::new(ScanCoordinator::new());
            let sync = SyncManager::new(
                env.db_path.clone(),
                coord,
                Arc::new(NoopEventSink),
                env.fast_config(),
            );
            sync.start();
            assert!(env.wait_until(Duration::from_secs(5), || env.photo_count() == 1));
            sync.shutdown();
        }

        // Modify filesystem while app is completely closed
        env.write_photo(&dir, "added_while_closed.jpg", b"offline-add");
        std::fs::remove_file(dir.join("before.jpg")).unwrap();

        // Second run: Layer C startup recovery detects offline changes automatically
        let coord2 = Arc::new(ScanCoordinator::new());
        let sync2 = SyncManager::new(
            env.db_path.clone(),
            coord2,
            Arc::new(NoopEventSink),
            env.fast_config(),
        );
        sync2.start();

        assert!(
            env.wait_until(Duration::from_secs(5), || {
                let conn = env.db.conn.lock().unwrap();
                let names: Vec<String> = conn
                    .prepare("SELECT file_name FROM photos")
                    .unwrap()
                    .query_map([], |r| r.get(0))
                    .unwrap()
                    .collect::<Result<Vec<_>, _>>()
                    .unwrap();
                names == vec!["added_while_closed.jpg"]
            }),
            "startup verification must detect files added/removed while closed"
        );

        let _ = root;
        sync2.shutdown();
    }

    #[test]
    fn p2_sync_005_offline_drive_preserves_photos_and_reconnect_syncs() {
        let env = TempSyncEnv::new("offline_reconnect");
        let dir = env.make_dir("RemovableDrive");
        env.write_photo(&dir, "stay.jpg", b"stay");
        let root = env.add_root(&dir);

        let coord = Arc::new(ScanCoordinator::new());
        let sync = SyncManager::new(
            env.db_path.clone(),
            coord,
            Arc::new(NoopEventSink),
            SyncConfig {
                debounce_duration: Duration::from_millis(100),
                periodic_interval: Duration::from_millis(300),
                retry_backoff: Duration::from_millis(150),
                max_queue_size: 64,
            },
        );
        sync.start();

        assert!(env.wait_until(Duration::from_secs(5), || env.photo_count() == 1));
        sync.shutdown();

        // Disconnect drive (remove directory) and run a scan -> photo MUST be preserved
        std::fs::remove_dir_all(&dir).unwrap();
        let coord_offline = Arc::new(ScanCoordinator::new());
        coord_offline.try_acquire().unwrap();
        let snap = run_scan_blocking_with_mode(
            env.db_path.clone(),
            coord_offline,
            Arc::new(NoopEventSink),
            Some(vec![root.id]),
            vec![],
            ScanMode::Incremental,
        )
        .unwrap();
        assert_eq!(snap.state, "failed");
        assert_eq!(
            env.photo_count(),
            1,
            "disconnected drive must preserve photos"
        );

        // Reconnect drive with an additional photo -> periodic/startup sync picks it up
        std::fs::create_dir_all(&dir).unwrap();
        env.write_photo(&dir, "stay.jpg", b"stay");
        env.write_photo(&dir, "reconnected.jpg", b"new-after-reconnect");

        let coord_re = Arc::new(ScanCoordinator::new());
        let sync_re = SyncManager::new(
            env.db_path.clone(),
            coord_re,
            Arc::new(NoopEventSink),
            env.fast_config(),
        );
        sync_re.start();
        assert!(
            env.wait_until(Duration::from_secs(5), || env.photo_count() == 2),
            "reconnected drive should sync new photos cleanly"
        );
        sync_re.shutdown();
    }

    #[test]
    fn p2_sync_006_queue_deduplication_and_bounded_overflow() {
        let env = TempSyncEnv::new("queue_bound");
        let coord = Arc::new(ScanCoordinator::new());
        let sync = SyncManager::new(
            env.db_path.clone(),
            coord,
            Arc::new(NoopEventSink),
            SyncConfig {
                debounce_duration: Duration::from_secs(60),
                periodic_interval: Duration::from_secs(60),
                retry_backoff: Duration::from_secs(60),
                max_queue_size: 3,
            },
        );

        // Deduplicate 20 repeated requests for root 1
        for _ in 0..20 {
            sync.enqueue_root(1, ScanMode::Incremental, false);
        }
        assert_eq!(sync.pending_count(), 1);

        // Enqueue beyond max_queue_size=3 -> bounded at 3 and sets full_rescan_needed
        sync.enqueue_root(2, ScanMode::Incremental, false);
        sync.enqueue_root(3, ScanMode::Incremental, false);
        sync.enqueue_root(4, ScanMode::Incremental, false);
        assert_eq!(sync.pending_count(), 3);
        assert!(sync.state.0.lock().unwrap().full_rescan_needed);
    }

    #[test]
    fn stage4_def07_retry_backoff_persists_across_requeues_and_caps_at_max_attempts() {
        let env = TempSyncEnv::new("s4_backoff");
        let coord = Arc::new(ScanCoordinator::new());
        let sync = SyncManager::new(
            env.db_path.clone(),
            coord,
            Arc::new(NoopEventSink),
            SyncConfig {
                debounce_duration: Duration::from_secs(60),
                periodic_interval: Duration::from_secs(60),
                retry_backoff: Duration::from_millis(50),
                max_queue_size: 16,
            },
        );

        // Simulate 3 consecutive failures after pop_due_job removes the entry each time
        for expected_attempt in 1..=MAX_RETRY_ATTEMPTS {
            sync.requeue_with_backoff(&[42], ScanMode::Quick);
            let st = sync.state.0.lock().unwrap();
            assert_eq!(st.retry_attempts.get(&42), Some(&expected_attempt));
            assert!(
                st.pending.contains_key(&42),
                "attempt {} should remain queued",
                expected_attempt
            );
        }

        // 4th failure exceeds MAX_RETRY_ATTEMPTS -> removed from tight retry queue
        sync.requeue_with_backoff(&[42], ScanMode::Quick);
        let st = sync.state.0.lock().unwrap();
        assert_eq!(st.retry_attempts.get(&42), Some(&(MAX_RETRY_ATTEMPTS + 1)));
        assert!(!st.pending.contains_key(&42));
    }

    #[test]
    fn stage4_manual_scan_clears_stale_pending_but_preserves_events_arriving_during_scan() {
        let env = TempSyncEnv::new("s4_manual_coalesce");
        let coord = Arc::new(ScanCoordinator::new());
        let sync = SyncManager::new(
            env.db_path.clone(),
            coord,
            Arc::new(NoopEventSink),
            SyncConfig {
                debounce_duration: Duration::from_secs(60),
                periodic_interval: Duration::from_secs(60),
                retry_backoff: Duration::from_secs(60),
                max_queue_size: 16,
            },
        );

        // Root 1 event arrives BEFORE manual scan starts
        sync.enqueue_root(1, ScanMode::Quick, false);
        std::thread::sleep(Duration::from_millis(15));
        let manual_started = Instant::now();
        std::thread::sleep(Duration::from_millis(15));
        // Root 2 event arrives DURING manual scan
        sync.enqueue_root(2, ScanMode::Quick, false);

        sync.notify_manual_scan_finished(Some(&[1, 2]), manual_started);

        let st = sync.state.0.lock().unwrap();
        assert!(
            !st.pending.contains_key(&1),
            "stale pre-scan pending entry for root 1 should be cleared"
        );
        assert!(
            st.pending.contains_key(&2),
            "event arriving during manual scan for root 2 must be preserved"
        );
    }

    #[test]
    fn stage4_dirty_paths_deduplicate_and_overflow_to_full_root() {
        let mut slot = Some(Vec::new());
        merge_dirty_path(&mut slot, PathBuf::from(r"D:\Photos\Album\sub\a.jpg"));
        merge_dirty_path(&mut slot, PathBuf::from(r"D:\Photos\Album"));
        merge_dirty_path(&mut slot, PathBuf::from(r"D:\Photos\Album\other.jpg"));

        // Parent `D:\Photos\Album` subsumes both children
        let list = slot.as_ref().expect("should still be targeted");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0], PathBuf::from(r"D:\Photos\Album"));

        // Pushing > MAX_DIRTY_PATHS_PER_ROOT distinct dirs overflows safely to None (FullRoot)
        for i in 0..=MAX_DIRTY_PATHS_PER_ROOT {
            merge_dirty_path(&mut slot, PathBuf::from(format!(r"D:\Photos\Dir_{}", i)));
        }
        assert!(
            slot.is_none(),
            "overflowing dirty paths must fall back to FullRoot"
        );
    }
}
