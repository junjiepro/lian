mod actions;
mod api;
pub mod approvals;
mod cloud;
mod collectors;
mod context;
mod db;
mod explore;
mod focus;
mod guardrails;
mod http_client;
mod ipc;
mod mesh;
mod notify;
mod onboarding;
mod otlp;
mod plugins;
mod secrets;
mod spaces;
mod state;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use lian_core::{
    daemon_info_path, data_dir, db_path, ipc_socket_path, now_ms, DaemonInfo, DEFAULT_PORT,
};
use tracing::info;

use crate::db::Db;
use crate::secrets::{harden_dir_permissions, write_secret_file};
use crate::state::AppState;

fn main() -> Result<()> {
    // Restrictive process umask so liand.sock, lian.db, lian.db-wal, and lian.db-shm
    // are created owner-only (0o600 / 0o700) with zero permission TOCTOU window.
    #[cfg(unix)]
    {
        // Darwin's mode_t is u16; Linux and the other supported Unix targets use u32.
        #[cfg(target_os = "macos")]
        type ModeT = u16;
        #[cfg(not(target_os = "macos"))]
        type ModeT = u32;
        extern "C" {
            fn umask(mask: ModeT) -> ModeT;
        }
        // SAFETY: Exact platform ABI, called before any worker threads are spawned.
        unsafe {
            umask(0o077);
        }
    }

    // Lean 2-worker Tokio runtime: a local background daemon does not need 16 worker stacks.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    runtime.block_on(async_main())
}

async fn async_main() -> Result<()> {
    let max_level = std::env::var("RUST_LOG")
        .ok()
        .and_then(|s| parse_log_level(&s))
        .unwrap_or(tracing::Level::INFO);
    let _ = tracing::subscriber::set_global_default(StderrLogger { max_level });

    let host = std::env::var("LIAN_HOST").unwrap_or_else(|_| "127.0.0.1".to_string());
    let port: u16 = std::env::var("LIAN_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(DEFAULT_PORT);

    let dir = data_dir();
    std::fs::create_dir_all(&dir)?;
    harden_dir_permissions(&dir);

    let addr = SocketAddr::new(host.trim_matches(['[', ']']).parse()?, port);
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let bound_port = listener.local_addr()?.port();

    let db = Db::open(&db_path())?;
    let state = AppState::init(db, host.clone(), bound_port)?;

    // Start low-latency local hook IPC listener (Unix socket on Linux/macOS).
    let ipc_path = ipc::spawn_hook_ipc(state.clone());

    let info = DaemonInfo {
        node_id: state.node.node_id.clone(),
        hostname: state.node.hostname.clone(),
        host: host.clone(),
        port: bound_port,
        token: state.token.clone(),
        ipc_path,
        public_key: state.public_key.clone(),
        pid: std::process::id(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        started_at: now_ms(),
    };

    write_daemon_info(&info)?;

    // Dedicated SQLite writer: no wakeups while clean, coalesce dirty bursts for 5s.
    let flusher_state = Arc::clone(&state);
    let flusher_handle = std::thread::Builder::new()
        .name("liand-db-flush".to_string())
        .spawn(move || {
            let (lock, cvar) = &flusher_state.db_flush_gate;
            let mut stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
            while !*stopped {
                if !flusher_state.has_dirty_db_changes() {
                    stopped = cvar.wait(stopped).unwrap_or_else(|e| e.into_inner());
                    continue;
                }
                let (guard, timeout) = cvar
                    .wait_timeout(stopped, Duration::from_secs(5))
                    .unwrap_or_else(|e| e.into_inner());
                stopped = guard;
                if *stopped {
                    break;
                }
                if !timeout.timed_out() {
                    continue;
                }
                drop(stopped);
                flusher_state.flush_dirty_tasks();
                stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
            }
            drop(stopped);
            flusher_state.flush_dirty_tasks();
        })?;

    state.spaces.spawn_watcher(state.clone());
    state.spaces.spawn_cli_collectors(state.clone());
    collectors::spawn_collectors(state.clone());
    state.plugins.start_enabled_rpc_plugins(&state);
    mesh::spawn_all_peers(&state);
    mesh::spawn_lan_beacon(state.clone(), bound_port);
    state.cloud.start_if_authenticated(&state);

    info!(
        "liand v{} listening on http://{}:{} (node={}, pubkey={}…)",
        info.version,
        host,
        bound_port,
        state.node.hostname,
        &state.public_key[..10.min(state.public_key.len())]
    );

    let router = api::build_router(state.clone());
    let server_result = axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal(state.clone()))
        .await;
    state.request_shutdown();

    // Flush any remaining dirty tasks to SQLite before exit.
    {
        let (lock, cvar) = &state.db_flush_gate;
        let mut stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
        *stopped = true;
        cvar.notify_all();
    }
    let _ = flusher_handle.join();
    state.flush_dirty_tasks();

    let _ = std::fs::remove_file(daemon_info_path());
    let _ = std::fs::remove_file(ipc_socket_path());
    server_result?;
    Ok(())
}

fn write_daemon_info(info: &DaemonInfo) -> Result<()> {
    let path = daemon_info_path();
    let json = serde_json::to_string_pretty(info)?;
    write_secret_file(&path, json.as_bytes())?;
    Ok(())
}

async fn shutdown_signal(state: Arc<AppState>) {
    let notify = &state.shutdown;
    let mut cancel = state.shutdown_token.clone();
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                info!("liand shutting down (Ctrl-C)...");
            }
            _ = async {
                if let Some(ref mut s) = sigterm {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {
                info!("liand shutting down (SIGTERM)...");
            }
            _ = notify.notified() => {
                info!("liand shutting down (API request)...");
            }
            _ = cancel.cancelled() => {}
        }
    }
    #[cfg(not(unix))]
    {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                info!("liand shutting down (Ctrl-C)...");
            }
            _ = notify.notified() => {
                info!("liand shutting down (API request)...");
            }
            _ = cancel.cancelled() => {}
        }
    }
    state.request_shutdown();
}

fn parse_log_level(raw: &str) -> Option<tracing::Level> {
    let token = raw
        .split(',')
        .filter_map(|part| part.rsplit('=').next())
        .next()?
        .trim();
    match token.to_ascii_lowercase().as_str() {
        "error" => Some(tracing::Level::ERROR),
        "warn" => Some(tracing::Level::WARN),
        "info" => Some(tracing::Level::INFO),
        "debug" => Some(tracing::Level::DEBUG),
        "trace" => Some(tracing::Level::TRACE),
        _ => None,
    }
}

/// Minimal zero-dependency `tracing::Subscriber` writing structured lines to stderr.
struct StderrLogger {
    max_level: tracing::Level,
}

struct MessageVisitor(String);

impl tracing::field::Visit for MessageVisitor {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        use std::fmt::Write as _;
        if !self.0.is_empty() {
            self.0.push(' ');
        }
        if field.name() == "message" {
            let _ = write!(&mut self.0, "{value:?}");
        } else {
            let _ = write!(&mut self.0, "{}={value:?}", field.name());
        }
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        use std::fmt::Write as _;
        if !self.0.is_empty() {
            self.0.push(' ');
        }
        if field.name() == "message" {
            self.0.push_str(value);
        } else {
            let _ = write!(&mut self.0, "{}={value}", field.name());
        }
    }
}

impl tracing::Subscriber for StderrLogger {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() <= self.max_level
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}
    fn enter(&self, _span: &tracing::span::Id) {}
    fn exit(&self, _span: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        if !self.enabled(event.metadata()) {
            return;
        }
        let mut visitor = MessageVisitor(String::new());
        event.record(&mut visitor);
        eprintln!(
            "{:>5} {}: {}",
            event.metadata().level(),
            event.metadata().target(),
            visitor.0
        );
    }
}
