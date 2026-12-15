pub mod acp;
pub mod aider;
pub mod claude_code;
pub mod cli;
pub mod codex;
pub mod cursor;
pub mod gemini;
pub mod opencode;
pub mod orca;
mod passive;
pub mod sysinfo_col;

pub(crate) use passive::home_dir;

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use lian_core::{CliMode, SourceConfig, SourceKind};
use tokio::sync::Notify;
use tracing::{debug, warn};

use crate::state::{AppState, CancelToken};

const FALLBACK_IDLE_POLL_SECS: u64 = 15;

static SHARED_SYSINFO: OnceLock<Arc<Mutex<sysinfo_col::SysinfoCollector>>> = OnceLock::new();
static SHARED_ORCA: OnceLock<Arc<Mutex<orca::OrcaAdapter>>> = OnceLock::new();

fn shared_sysinfo() -> Arc<Mutex<sysinfo_col::SysinfoCollector>> {
    SHARED_SYSINFO
        .get_or_init(|| Arc::new(Mutex::new(sysinfo_col::SysinfoCollector::new())))
        .clone()
}

fn shared_orca() -> Arc<Mutex<orca::OrcaAdapter>> {
    SHARED_ORCA
        .get_or_init(|| Arc::new(Mutex::new(orca::OrcaAdapter::new())))
        .clone()
}

pub fn spawn_collectors(state: Arc<AppState>) {
    // 1. Seed metrics immediately, then sleep until a Detail subscriber wakes us.
    // Only Detail subscribers pay for 2–3s process/top-8 refreshes.
    let sys_state = Arc::clone(&state);
    let sys_collector = shared_sysinfo();
    tokio::spawn(async move {
        let mut force = true;
        loop {
            let notified = sys_state.detail_wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let detail = sys_state.has_detail_subscribers();
            let src = sys_state.sources.get("sysinfo").map(|s| s.clone());
            let interval = match src {
                Some(s) if s.enabled => {
                    let st = Arc::clone(&sys_state);
                    let col = Arc::clone(&sys_collector);
                    let interval_ms = if detail {
                        s.interval_ms.clamp(2000, 3000)
                    } else {
                        30_000
                    };
                    let _ = tokio::task::spawn_blocking(move || {
                        if let Ok(mut guard) = col.lock() {
                            if detail {
                                guard.collect(&st, &s, force);
                            } else {
                                guard.collect_summary(&st, &s, force);
                            }
                        }
                    })
                    .await;
                    interval_ms
                }
                _ => 30_000,
            };
            force = false;
            tokio::select! {
                _ = &mut notified => { force = true; }
                _ = tokio::time::sleep(Duration::from_millis(interval)), if detail => {}
            }
        }
    });

    // Event-driven wakeup notifications for passive filesystem/SQLite collectors.
    let claude_wake = Arc::new(Notify::new());
    let codex_wake = Arc::new(Notify::new());
    let orca_wake = Arc::new(Notify::new());

    #[cfg(target_os = "linux")]
    linux_inotify::spawn_fs_watcher(
        Arc::clone(&claude_wake),
        Arc::clone(&codex_wake),
        Arc::clone(&orca_wake),
    );

    // 2. Orca passive read-only adapter (blocking SQLite off Tokio workers + event-driven wakeup)
    let orca_state = Arc::clone(&state);
    let orca_adapter = shared_orca();
    let orca_notify = Arc::clone(&orca_wake);
    tokio::spawn(async move {
        #[cfg(not(target_os = "linux"))]
        let mut last_dir_sig: Option<u64> = None;

        loop {
            let src = orca_state.sources.get("orca").map(|s| s.clone());
            if let Some(s) = src {
                if s.enabled {
                    let st = Arc::clone(&orca_state);
                    let adapter = Arc::clone(&orca_adapter);
                    let _ = tokio::task::spawn_blocking(move || {
                        if let Ok(mut guard) = adapter.lock() {
                            guard.poll(&st, &s, false);
                        }
                    })
                    .await;
                }
            }

            #[cfg(target_os = "linux")]
            {
                tokio::select! {
                    _ = orca_notify.notified() => {}
                    _ = tokio::time::sleep(Duration::from_secs(FALLBACK_IDLE_POLL_SECS)) => {}
                }
            }

            #[cfg(not(target_os = "linux"))]
            {
                let _ = &orca_notify;
                let dir = orca::orca_home_dir();
                let new_sig = tokio::task::spawn_blocking(move || dir_mtime_signature(&dir, 0))
                    .await
                    .ok()
                    .flatten();
                let changed = new_sig != last_dir_sig;
                last_dir_sig = new_sig;
                let sleep_secs = if changed { 4 } else { FALLBACK_IDLE_POLL_SECS };
                tokio::time::sleep(Duration::from_secs(sleep_secs)).await;
            }
        }
    });

    // 3. Claude Code passive session scanner (complements real-time hooks)
    let claude_state = Arc::clone(&state);
    let claude_notify = Arc::clone(&claude_wake);
    tokio::spawn(async move {
        #[cfg(not(target_os = "linux"))]
        let mut last_dir_sig: Option<u64> = None;

        loop {
            let enabled = claude_state
                .sources
                .get("claude-code")
                .map(|s| s.enabled)
                .unwrap_or(false);
            if enabled {
                let st = Arc::clone(&claude_state);
                let _ = tokio::task::spawn_blocking(move || {
                    claude_code::poll_sessions(&st);
                })
                .await;
            }

            #[cfg(target_os = "linux")]
            {
                tokio::select! {
                    _ = claude_notify.notified() => {}
                    _ = tokio::time::sleep(Duration::from_secs(FALLBACK_IDLE_POLL_SECS)) => {}
                }
            }

            #[cfg(not(target_os = "linux"))]
            {
                let _ = &claude_notify;
                let dir = claude_code::claude_sessions_dir();
                let new_sig = tokio::task::spawn_blocking(move || dir_mtime_signature(&dir, 0))
                    .await
                    .ok()
                    .flatten();
                let changed = new_sig != last_dir_sig;
                last_dir_sig = new_sig;
                let sleep_secs = if changed { 4 } else { FALLBACK_IDLE_POLL_SECS };
                tokio::time::sleep(Duration::from_secs(sleep_secs)).await;
            }
        }
    });

    // 4. Codex passive session scanner (complements notify hook)
    let codex_state = Arc::clone(&state);
    let codex_notify = Arc::clone(&codex_wake);
    tokio::spawn(async move {
        #[cfg(not(target_os = "linux"))]
        let mut last_dir_sig: Option<u64> = None;

        loop {
            let enabled = codex_state
                .sources
                .get("codex")
                .map(|s| s.enabled)
                .unwrap_or(false);
            if enabled {
                let st = Arc::clone(&codex_state);
                let _ = tokio::task::spawn_blocking(move || {
                    codex::poll_sessions(&st);
                })
                .await;
            }

            #[cfg(target_os = "linux")]
            {
                tokio::select! {
                    _ = codex_notify.notified() => {}
                    _ = tokio::time::sleep(Duration::from_secs(FALLBACK_IDLE_POLL_SECS)) => {}
                }
            }

            #[cfg(not(target_os = "linux"))]
            {
                let _ = &codex_notify;
                let dir = codex::codex_sessions_dir();
                let new_sig = tokio::task::spawn_blocking(move || dir_mtime_signature(&dir, 3))
                    .await
                    .ok()
                    .flatten();
                let changed = new_sig != last_dir_sig;
                last_dir_sig = new_sig;
                let sleep_secs = if changed { 4 } else { FALLBACK_IDLE_POLL_SECS };
                tokio::time::sleep(Duration::from_secs(sleep_secs)).await;
            }
        }
    });

    // One bounded off-runtime scanner; retain adapters for tools first launched after liand.
    // Missing roots are inexpensive read_dir failures at the shared 15-second idle cadence.
    let passive_state = Arc::clone(&state);
    tokio::spawn(async move {
        let mut adapters = match tokio::task::spawn_blocking(|| {
            [
                opencode::collector(),
                gemini::collector(),
                cursor::collector(),
                aider::collector(),
            ]
            .into_iter()
            .collect::<Vec<_>>()
        })
        .await
        {
            Ok(adapters) if !adapters.is_empty() => adapters,
            _ => return,
        };
        loop {
            let st = Arc::clone(&passive_state);
            adapters = match tokio::task::spawn_blocking(move || {
                for adapter in &mut adapters {
                    adapter.poll(&st);
                }
                adapters
            })
            .await
            {
                Ok(adapters) => adapters,
                Err(_) => return,
            };
            tokio::time::sleep(Duration::from_secs(FALLBACK_IDLE_POLL_SECS)).await;
        }
    });

    // 5. Generic CLI sources (poll & stream)
    let initial_cli: Vec<SourceConfig> = state
        .sources
        .iter()
        .filter(|e| e.value().kind == SourceKind::Cli && e.value().enabled)
        .map(|e| e.value().clone())
        .collect();

    for src in initial_cli {
        spawn_cli_source(Arc::clone(&state), src);
    }

    // 6. TTL Reaper
    let reaper_state = Arc::clone(&state);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(10)).await;
            reaper_state.reap_expired_tasks();
        }
    });
}

/// Cancel and remove any active poll/stream loop for `source_id`.
pub fn cancel_source(state: &AppState, source_id: &str) {
    if let Some((_, tok)) = state.source_tokens.remove(source_id) {
        tok.cancel();
    }
}

pub fn spawn_cli_source(state: Arc<AppState>, source: SourceConfig) {
    let source_id = source.id.clone();

    // Cancel any existing loop for this source before starting a fresh one.
    if let Some((_, prev)) = state.source_tokens.remove(&source_id) {
        prev.cancel();
    }
    let mut token = CancelToken::new();
    state.source_tokens.insert(source_id.clone(), token.clone());

    tokio::spawn(async move {
        if source.mode == CliMode::Stream {
            if let Err(e) = cli::run_stream(Arc::clone(&state), &source, token).await {
                warn!("CLI stream source {} exited: {}", source_id, e);
            }
            return;
        }

        loop {
            if token.is_cancelled() {
                break;
            }
            let latest = match state.sources.get(&source_id) {
                Some(s) => s.clone(),
                None => break,
            };
            if latest.enabled {
                tokio::select! {
                    _ = token.cancelled() => break,
                    _ = cli::run_poll_once(&state, &latest) => {}
                }
            }
            let sleep_ms = latest.interval_ms.max(2000);
            tokio::select! {
                _ = token.cancelled() => break,
                _ = tokio::time::sleep(Duration::from_millis(sleep_ms)) => {}
            }
        }
    });
}

pub async fn run_source_once(state: &Arc<AppState>, source: &SourceConfig) {
    debug!("Manual refresh triggered for source {}", source.id);
    match source.kind {
        SourceKind::Cli => cli::run_poll_once(state, source).await,
        SourceKind::BuiltinSysinfo => {
            let st = Arc::clone(state);
            let src = source.clone();
            let col = shared_sysinfo();
            let _ = tokio::task::spawn_blocking(move || {
                if let Ok(mut guard) = col.lock() {
                    guard.collect(&st, &src, true);
                }
            })
            .await;
        }
        SourceKind::ClaudeCode => {
            let st = Arc::clone(state);
            let _ = tokio::task::spawn_blocking(move || {
                claude_code::poll_sessions(&st);
            })
            .await;
        }
        SourceKind::Codex => {
            let st = Arc::clone(state);
            let _ = tokio::task::spawn_blocking(move || {
                codex::poll_sessions(&st);
            })
            .await;
        }
        SourceKind::Orca => {
            let st = Arc::clone(state);
            let src = source.clone();
            let adapter = shared_orca();
            let _ = tokio::task::spawn_blocking(move || {
                if let Ok(mut guard) = adapter.lock() {
                    guard.poll(&st, &src, true);
                }
            })
            .await;
        }
        SourceKind::StdioRpc => {
            let _ = state.plugins.send_refresh(&source.id).await;
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn dir_mtime_signature(root: &std::path::Path, max_depth: usize) -> Option<u64> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    use std::time::UNIX_EPOCH;

    fn visit(dir: &std::path::Path, depth: usize, max_depth: usize, h: &mut DefaultHasher) {
        if let Ok(meta) = std::fs::metadata(dir) {
            if let Ok(mtime) = meta.modified() {
                if let Ok(dur) = mtime.duration_since(UNIX_EPOCH) {
                    dur.as_nanos().hash(h);
                }
            }
        }
        if depth >= max_depth {
            return;
        }
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    visit(&p, depth + 1, max_depth, h);
                }
            }
        }
    }

    if !root.exists() {
        return None;
    }
    let mut h = DefaultHasher::new();
    visit(root, 0, max_depth, &mut h);
    Some(h.finish())
}

#[cfg(target_os = "linux")]
mod linux_inotify {
    use std::collections::{HashMap, HashSet};
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::Duration;

    use tokio::io::unix::AsyncFd;
    use tokio::sync::Notify;
    use tracing::debug;

    use super::{claude_code, codex, orca};

    const DEBOUNCE_MS: u64 = 250;
    const WATCH_REFRESH_SECS: u64 = 30;
    const WATCH_MASK: u32 = libc::IN_MODIFY
        | libc::IN_CLOSE_WRITE
        | libc::IN_CREATE
        | libc::IN_MOVED_TO
        | libc::IN_DELETE
        | libc::IN_ATTRIB
        | libc::IN_DELETE_SELF
        | libc::IN_MOVE_SELF;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum WatchTarget {
        Claude,
        Codex,
        Orca,
    }

    struct Watch {
        target: WatchTarget,
        path: PathBuf,
        dev: u64,
        ino: u64,
    }

    fn invalidate_watch(
        fd: RawFd,
        wd: libc::c_int,
        wd_map: &mut HashMap<libc::c_int, Watch>,
        paths: &mut HashSet<PathBuf>,
    ) {
        if let Some(watch) = wd_map.remove(&wd) {
            paths.remove(&watch.path);
            // SAFETY: fd is the live inotify descriptor; an already ignored wd is harmless.
            unsafe {
                libc::inotify_rm_watch(fd, wd);
            }
        }
    }

    fn add_watch(
        fd: RawFd,
        dir: &Path,
        target: WatchTarget,
        wd_map: &mut HashMap<libc::c_int, Watch>,
        watched_paths: &mut HashSet<PathBuf>,
    ) {
        if !dir.is_dir() || watched_paths.contains(dir) {
            return;
        }
        let Ok(meta) = dir.metadata() else {
            return;
        };
        let Ok(c_path) = CString::new(dir.as_os_str().as_bytes()) else {
            return;
        };
        // SAFETY: fd is a valid inotify descriptor and c_path is NUL-terminated.
        let wd = unsafe { libc::inotify_add_watch(fd, c_path.as_ptr(), WATCH_MASK) };
        if wd >= 0 {
            if let Some(old) = wd_map.insert(
                wd,
                Watch {
                    target,
                    path: dir.to_path_buf(),
                    dev: meta.dev(),
                    ino: meta.ino(),
                },
            ) {
                watched_paths.remove(&old.path);
            }
            watched_paths.insert(dir.to_path_buf());
        }
    }

    fn add_watch_recursive(
        fd: RawFd,
        dir: &Path,
        depth: usize,
        max_depth: usize,
        target: WatchTarget,
        wd_map: &mut HashMap<libc::c_int, Watch>,
        watched_paths: &mut HashSet<PathBuf>,
    ) {
        add_watch(fd, dir, target, wd_map, watched_paths);
        if depth >= max_depth {
            return;
        }
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    add_watch_recursive(
                        fd,
                        &p,
                        depth + 1,
                        max_depth,
                        target,
                        wd_map,
                        watched_paths,
                    );
                }
            }
        }
    }

    fn sync_watches(
        fd: RawFd,
        wd_map: &mut HashMap<libc::c_int, Watch>,
        watched_paths: &mut HashSet<PathBuf>,
    ) {
        // Paths can be atomically replaced between events (or during an overflow).
        // Comparing device/inode catches that even when the pathname still exists.
        let invalid: Vec<_> = wd_map
            .iter()
            .filter(|(_, watch)| {
                !watch.path.metadata().is_ok_and(|meta| {
                    meta.is_dir() && meta.dev() == watch.dev && meta.ino() == watch.ino
                })
            })
            .map(|(wd, _)| *wd)
            .collect();
        for wd in invalid {
            invalidate_watch(fd, wd, wd_map, watched_paths);
        }
        for (root, target) in [
            (claude_code::claude_sessions_dir(), WatchTarget::Claude),
            (codex::codex_sessions_dir(), WatchTarget::Codex),
            (orca::orca_home_dir(), WatchTarget::Orca),
        ] {
            if let Some(parent) = root.parent() {
                add_watch(fd, parent, target, wd_map, watched_paths);
            }
        }
        add_watch(
            fd,
            &claude_code::claude_sessions_dir(),
            WatchTarget::Claude,
            wd_map,
            watched_paths,
        );
        add_watch_recursive(
            fd,
            &codex::codex_sessions_dir(),
            0,
            3,
            WatchTarget::Codex,
            wd_map,
            watched_paths,
        );
        add_watch(
            fd,
            &orca::orca_home_dir(),
            WatchTarget::Orca,
            wd_map,
            watched_paths,
        );
    }

    pub fn spawn_fs_watcher(
        claude_wake: Arc<Notify>,
        codex_wake: Arc<Notify>,
        orca_wake: Arc<Notify>,
    ) {
        // SAFETY: inotify_init1 with IN_NONBLOCK | IN_CLOEXEC has no pointer arguments.
        let raw_fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if raw_fd < 0 {
            debug!("Linux inotify unavailable; falling back to periodic collector poll");
            return;
        }

        // SAFETY: raw_fd >= 0 is a freshly created, exclusively owned non-blocking inotify fd,
        // and OwnedFd keeps it open for the entire lifetime of AsyncFd.
        let owned = unsafe { OwnedFd::from_raw_fd(raw_fd) };
        let async_fd = match unsafe { AsyncFd::register(owned) } {
            Ok(afd) => afd,
            Err(e) => {
                debug!("AsyncFd registration for inotify failed: {}", e);
                return;
            }
        };

        tokio::spawn(async move {
            let mut wd_map: HashMap<libc::c_int, Watch> = HashMap::new();
            let mut watched_paths: HashSet<PathBuf> = HashSet::new();
            sync_watches(async_fd.as_raw_fd(), &mut wd_map, &mut watched_paths);

            let mut pending_claude = false;
            let mut pending_codex = false;
            let mut pending_orca = false;
            let mut pending_rescan = false;
            let mut debounce_active = false;

            let debounce_sleep = tokio::time::sleep(Duration::from_millis(DEBOUNCE_MS));
            tokio::pin!(debounce_sleep);
            let mut refresh_interval =
                tokio::time::interval(Duration::from_secs(WATCH_REFRESH_SECS));
            refresh_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            let mut buf = [0u8; 4096];

            loop {
                tokio::select! {
                    ready = async_fd.readable() => {
                        let Ok(mut guard) = ready else {
                            break;
                        };
                        let fd = async_fd.as_raw_fd();
                        let mut saw_any = false;
                        loop {
                            // SAFETY: buf is a valid writable stack buffer.
                            let n = unsafe {
                                libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len())
                            };
                            if n < 0 {
                                match std::io::Error::last_os_error().kind() {
                                    std::io::ErrorKind::Interrupted => continue,
                                    std::io::ErrorKind::WouldBlock => {
                                        guard.clear_ready();
                                        break;
                                    }
                                    kind => {
                                        debug!(
                                            "Linux inotify read failed ({:?}); stopping fs watcher",
                                            kind
                                        );
                                        guard.clear_ready();
                                        return;
                                    }
                                }
                            }
                            if n == 0 {
                                guard.clear_ready();
                                return;
                            }
                            let n = n as usize;
                            let mut offset = 0usize;
                            let hdr_size = std::mem::size_of::<libc::inotify_event>();
                            while offset + hdr_size <= n {
                                // SAFETY: bounds checked above; read_unaligned handles alignment safely.
                                let ev = unsafe {
                                    std::ptr::read_unaligned(
                                        buf.as_ptr().add(offset) as *const libc::inotify_event
                                    )
                                };
                                if ev.mask & libc::IN_Q_OVERFLOW != 0 {
                                    // Rebuild all descriptors after a queue overflow, not just paths.
                                    let descriptors: Vec<_> = wd_map.keys().copied().collect();
                                    for wd in descriptors {
                                        invalidate_watch(fd, wd, &mut wd_map, &mut watched_paths);
                                    }
                                    saw_any = true;
                                    pending_claude = true;
                                    pending_codex = true;
                                    pending_orca = true;
                                    pending_rescan = true;
                                }
                                if let Some(target) = wd_map.get(&ev.wd).map(|watch| watch.target) {
                                    saw_any = true;
                                    match target {
                                        WatchTarget::Claude => pending_claude = true,
                                        WatchTarget::Codex => pending_codex = true,
                                        WatchTarget::Orca => pending_orca = true,
                                    }
                                    if ev.mask & (libc::IN_IGNORED | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF) != 0 {
                                        invalidate_watch(fd, ev.wd, &mut wd_map, &mut watched_paths);
                                        pending_rescan = true;
                                    }
                                    if (ev.mask & libc::IN_ISDIR) != 0
                                        && (ev.mask & (libc::IN_CREATE | libc::IN_MOVED_TO | libc::IN_DELETE)) != 0 {
                                        pending_rescan = true;
                                    }
                                }
                                let step = hdr_size.saturating_add(ev.len as usize);
                                if step == 0 {
                                    break;
                                }
                                offset = offset.saturating_add(step);
                            }
                        }

                        if saw_any && !debounce_active {
                            debounce_active = true;
                            debounce_sleep.as_mut().reset(
                                tokio::time::Instant::now() + Duration::from_millis(DEBOUNCE_MS)
                            );
                        }
                    }
                    _ = &mut debounce_sleep, if debounce_active => {
                        debounce_active = false;
                        if pending_rescan {
                            pending_rescan = false;
                            sync_watches(async_fd.as_raw_fd(), &mut wd_map, &mut watched_paths);
                        }
                        if pending_claude {
                            pending_claude = false;
                            claude_wake.notify_one();
                        }
                        if pending_codex {
                            pending_codex = false;
                            codex_wake.notify_one();
                        }
                        if pending_orca {
                            pending_orca = false;
                            orca_wake.notify_one();
                        }
                    }
                    _ = refresh_interval.tick() => {
                        sync_watches(async_fd.as_raw_fd(), &mut wd_map, &mut watched_paths);
                    }
                }
            }
        });
    }
}
