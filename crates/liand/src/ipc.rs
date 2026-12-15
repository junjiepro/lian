use std::sync::Arc;

use lian_core::constant_time_eq;
use serde_json::Value;
use tracing::{debug, warn};

use crate::collectors;
use crate::state::AppState;

const MAX_IPC_FRAME_BYTES: usize = 262_144; // 256 KiB

/// Dispatch an authenticated hook payload from either HTTP or local fast IPC.
pub fn dispatch_hook(state: &Arc<AppState>, provider: &str, body: Value) -> bool {
    match provider {
        "claude-code" | "claude" => {
            collectors::claude_code::ingest_hook(state, body);
            true
        }
        "codex" => {
            collectors::codex::ingest_hook(state, body);
            true
        }
        "opencode" => {
            collectors::opencode::ingest_hook(state, body);
            true
        }
        "gemini" => {
            collectors::gemini::ingest_hook(state, body);
            true
        }
        "cursor" => {
            collectors::cursor::ingest_hook(state, body);
            true
        }
        "aider" => {
            collectors::aider::ingest_hook(state, body);
            true
        }
        "orca" => {
            collectors::orca::ingest_hook(state, body);
            true
        }
        other => {
            warn!("Unknown hook provider: {}", other);
            false
        }
    }
}

/// Spawn the low-latency local IPC hook listener.
///
/// Binary frame format (`lian hook` fast path):
/// `[u32_le payload_len][u8 provider_len][provider_bytes][u8 token_len][token_bytes][raw_json_bytes]`
/// Server replies with a single status byte (`b'1'` = ok, `b'0'` = rejected/error).
#[cfg(unix)]
pub fn spawn_hook_ipc(state: Arc<AppState>) -> Option<String> {
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::UnixListener;
    use tokio::sync::Semaphore;

    use crate::secrets::harden_file_permissions;

    const MAX_CONCURRENT_IPC: usize = 64;
    const IPC_IO_TIMEOUT: Duration = Duration::from_millis(500);

    let path = lian_core::ipc_socket_path();
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            warn!("Failed to bind local hook UDS {}: {}", path.display(), e);
            return None;
        }
    };
    harden_file_permissions(&path);
    let path_str = path.to_string_lossy().to_string();
    let sem = Arc::new(Semaphore::new(MAX_CONCURRENT_IPC));

    tokio::spawn(async move {
        loop {
            let Ok(permit) = Arc::clone(&sem).acquire_owned().await else {
                break;
            };
            let (mut stream, _) = match listener.accept().await {
                Ok(pair) => pair,
                Err(e) => {
                    drop(permit);
                    debug!("Hook UDS accept error: {}", e);
                    continue;
                }
            };
            let st = Arc::clone(&state);
            tokio::spawn(async move {
                let _permit = permit;
                let _ = tokio::time::timeout(IPC_IO_TIMEOUT, async {
                    let mut len_buf = [0u8; 4];
                    if stream.read_exact(&mut len_buf).await.is_err() {
                        return;
                    }
                    let frame_len = u32::from_le_bytes(len_buf) as usize;
                    if frame_len < 2 || frame_len > MAX_IPC_FRAME_BYTES {
                        let _ = stream.write_all(b"0").await;
                        return;
                    }
                    let mut buf = vec![0u8; frame_len];
                    if stream.read_exact(&mut buf).await.is_err() {
                        return;
                    }
                    let ok = tokio::task::spawn_blocking(move || handle_ipc_frame(&st, &buf))
                        .await
                        .unwrap_or(false);
                    let _ = stream.write_all(if ok { b"1" } else { b"0" }).await;
                })
                .await;
            });
        }
    });

    Some(path_str)
}

#[cfg(not(unix))]
pub fn spawn_hook_ipc(_state: Arc<AppState>) -> Option<String> {
    // On Windows, `lian hook` uses direct raw TcpStream HTTP/1.1 loopback (no proxy, pre-Tokio).
    None
}

fn handle_ipc_frame(state: &Arc<AppState>, buf: &[u8]) -> bool {
    let prov_len = buf[0] as usize;
    if buf.len() < 1 + prov_len + 1 {
        return false;
    }
    let Ok(provider) = std::str::from_utf8(&buf[1..1 + prov_len]) else {
        return false;
    };
    let tok_len = buf[1 + prov_len] as usize;
    let body_start = 1 + prov_len + 1 + tok_len;
    if buf.len() < body_start {
        return false;
    }
    let Ok(token) = std::str::from_utf8(&buf[1 + prov_len + 1..body_start]) else {
        return false;
    };
    if !constant_time_eq(token, &state.token) {
        warn!(
            "Rejected unauthorized hook IPC frame for provider {}",
            provider
        );
        return false;
    }
    let body_bytes = &buf[body_start..];
    let body: Value = if body_bytes.is_empty() {
        serde_json::json!({})
    } else {
        match serde_json::from_slice::<Value>(body_bytes) {
            Ok(body) => body,
            Err(_) => return false,
        }
    };
    dispatch_hook(state, provider, body)
}
