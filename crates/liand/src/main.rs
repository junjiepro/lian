mod actions;
mod api;
mod cloud;
mod collectors;
mod context;
mod db;
mod explore;
mod focus;
mod guardrails;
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
use tracing_subscriber::{filter::Targets, prelude::*};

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
    // Target/level directives retain normal RUST_LOG support without linking a regex engine.
    let filter = std::env::var("RUST_LOG")
        .ok()
        .and_then(|s| s.parse::<Targets>().ok())
        .unwrap_or_else(|| Targets::new().with_target("liand", tracing::Level::INFO));
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_filter(filter))
        .init();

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

    let shutdown_notify = state.shutdown.clone();
    let router = api::build_router(state.clone());
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal(shutdown_notify))
        .await?;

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
    Ok(())
}

fn write_daemon_info(info: &DaemonInfo) -> Result<()> {
    let path = daemon_info_path();
    let json = serde_json::to_string_pretty(info)?;
    write_secret_file(&path, json.as_bytes())?;
    Ok(())
}

async fn shutdown_signal(notify: Arc<tokio::sync::Notify>) {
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
        }
    }
}
