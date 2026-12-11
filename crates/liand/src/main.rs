mod actions;
mod api;
mod cloud;
mod collectors;
mod db;
mod mesh;
mod notify;
mod plugins;
mod state;

use std::net::SocketAddr;

use anyhow::Result;
use lian_core::{daemon_info_path, data_dir, db_path, now_ms, DaemonInfo, DEFAULT_PORT};
use tracing::info;
use tracing_subscriber::EnvFilter;

use crate::db::Db;
use crate::state::AppState;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("liand=info")),
        )
        .init();

    let host = std::env::var("LIAN_HOST").unwrap_or_else(|_| "127.0.0.1".to_string());
    let port: u16 = std::env::var("LIAN_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(DEFAULT_PORT);

    std::fs::create_dir_all(data_dir())?;
    let addr = SocketAddr::new(host.trim_matches(['[', ']']).parse()?, port);
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let bound_port = listener.local_addr()?.port();

    let db = Db::open(&db_path())?;
    let state = AppState::init(db, host.clone(), bound_port)?;

    let info = DaemonInfo {
        node_id: state.node.node_id.clone(),
        hostname: state.node.hostname.clone(),
        host: host.clone(),
        port: bound_port,
        token: state.token.clone(),
        public_key: state.public_key.clone(),
        pid: std::process::id(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        started_at: now_ms(),
    };

    write_daemon_info(&info)?;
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
    let router = api::build_router(state);
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal(shutdown_notify))
        .await?;

    let _ = std::fs::remove_file(daemon_info_path());
    Ok(())
}

fn write_daemon_info(info: &DaemonInfo) -> Result<()> {
    let path = daemon_info_path();
    let json = serde_json::to_string_pretty(info)?;
    std::fs::write(&path, json)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

async fn shutdown_signal(notify: std::sync::Arc<tokio::sync::Notify>) {
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            info!("liand shutting down (Ctrl-C)...");
        }
        _ = notify.notified() => {
            info!("liand shutting down (API request)...");
        }
    }
}
