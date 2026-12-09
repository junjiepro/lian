pub mod claude_code;
pub mod cli;
pub mod codex;
pub mod orca;
pub mod sysinfo_col;

use std::sync::Arc;
use std::time::Duration;

use lian_core::{CliMode, SourceConfig, SourceKind};
use tracing::{debug, warn};

use crate::state::AppState;

pub fn spawn_collectors(state: Arc<AppState>) {
    // Shared Sysinfo instance wrapped for periodic refresh
    let sys_state = Arc::clone(&state);
    tokio::spawn(async move {
        let mut collector = sysinfo_col::SysinfoCollector::new();
        loop {
            let src = sys_state.sources.get("sysinfo").map(|s| s.clone());
            let interval = match src {
                Some(s) if s.enabled => {
                    collector.collect(&sys_state, &s);
                    s.interval_ms.max(1000)
                }
                _ => 5000,
            };
            tokio::time::sleep(Duration::from_millis(interval)).await;
        }
    });

    // Orca passive read-only adapter
    let orca_state = Arc::clone(&state);
    tokio::spawn(async move {
        let mut adapter = orca::OrcaAdapter::new();
        loop {
            let src = orca_state.sources.get("orca").map(|s| s.clone());
            let interval = match src {
                Some(s) if s.enabled => {
                    adapter.poll(&orca_state, &s);
                    s.interval_ms.max(1500)
                }
                _ => 5000,
            };
            tokio::time::sleep(Duration::from_millis(interval)).await;
        }
    });

    // Claude Code passive session scanner (complements real-time hooks)
    let claude_state = Arc::clone(&state);
    tokio::spawn(async move {
        loop {
            let src = claude_state.sources.get("claude-code").map(|s| s.clone());
            let interval = match src {
                Some(s) if s.enabled => {
                    claude_code::poll_sessions(&claude_state);
                    s.interval_ms.max(2000)
                }
                _ => 5000,
            };
            tokio::time::sleep(Duration::from_millis(interval)).await;
        }
    });

    // Codex passive session scanner (complements notify hook)
    let codex_state = Arc::clone(&state);
    tokio::spawn(async move {
        loop {
            let src = codex_state.sources.get("codex").map(|s| s.clone());
            let interval = match src {
                Some(s) if s.enabled => {
                    codex::poll_sessions(&codex_state);
                    s.interval_ms.max(2000)
                }
                _ => 5000,
            };
            tokio::time::sleep(Duration::from_millis(interval)).await;
        }
    });

    // Generic CLI sources (poll & stream)
    let initial_cli: Vec<SourceConfig> = state
        .sources
        .iter()
        .filter(|e| e.value().kind == SourceKind::Cli)
        .map(|e| e.value().clone())
        .collect();

    for src in initial_cli {
        spawn_cli_source(Arc::clone(&state), src);
    }

    // TTL Reaper
    let reaper_state = Arc::clone(&state);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(10)).await;
            reaper_state.reap_expired_tasks();
        }
    });
}

pub fn spawn_cli_source(state: Arc<AppState>, source: SourceConfig) {
    let source_id = source.id.clone();
    tokio::spawn(async move {
        if source.mode == CliMode::Stream {
            if let Err(e) = cli::run_stream(Arc::clone(&state), &source).await {
                warn!("CLI stream source {} exited: {}", source_id, e);
            }
            return;
        }

        loop {
            let latest = match state.sources.get(&source_id) {
                Some(s) => s.clone(),
                None => break,
            };
            if latest.enabled {
                cli::run_poll_once(&state, &latest).await;
            }
            tokio::time::sleep(Duration::from_millis(latest.interval_ms.max(2000))).await;
        }
    });
}

pub async fn run_source_once(state: &Arc<AppState>, source: &SourceConfig) {
    debug!("Manual refresh triggered for source {}", source.id);
    match source.kind {
        SourceKind::Cli => cli::run_poll_once(state, source).await,
        SourceKind::BuiltinSysinfo => {
            let mut c = sysinfo_col::SysinfoCollector::new();
            tokio::time::sleep(Duration::from_millis(200)).await;
            c.collect(state, source);
        }
        SourceKind::ClaudeCode => claude_code::poll_sessions(state),
        SourceKind::Codex => codex::poll_sessions(state),
        SourceKind::Orca => {
            let mut a = orca::OrcaAdapter::new();
            a.poll(state, source);
        }
        SourceKind::StdioRpc => {
            let _ = state.plugins.send_refresh(&source.id).await;
        }
    }
}
