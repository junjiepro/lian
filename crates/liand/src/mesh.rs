use std::net::{SocketAddr, UdpSocket};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message as AxumMsg, WebSocket};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use lian_core::{
    constant_time_eq, now_ms, ActionResult, DiscoveredPeer, PeerConfig, PeerPermission,
    PeerTransport, PeerWireFrame, TrustedPeer, WsServerFrame, DISCOVERY_PORT,
};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519};
use tokio::process::Command;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message as TungMsg;
use tracing::{debug, info, warn};

use crate::actions;
use crate::collectors;
use crate::db::Db;
use crate::secrets::SecretStore;
use crate::state::{AppState, CancelToken};

const ED25519_SECRET_KEY: &str = "ed25519_signing_key";

/// Load or generate a persistent Ed25519 keypair stored in `SecretStore` (OS Keychain / 0o600 fallback),
/// migrating any legacy key stored in SQLite `meta`.
pub fn load_or_create_signing_key(
    db: &Db,
    secrets: &SecretStore,
) -> anyhow::Result<(Ed25519KeyPair, String)> {
    let raw_b64 = if let Some(val) = secrets.get(ED25519_SECRET_KEY) {
        val
    } else if let Some(legacy) = db.get_meta(ED25519_SECRET_KEY)? {
        secrets.try_set(ED25519_SECRET_KEY, &legacy)?;
        db.delete_meta(ED25519_SECRET_KEY)?;
        legacy
    } else if let Some(legacy) = db.get_meta("ed25519_privkey")? {
        secrets.try_set(ED25519_SECRET_KEY, &legacy)?;
        db.delete_meta("ed25519_privkey")?;
        legacy
    } else {
        let mut seed = [0u8; 32];
        SystemRandom::new()
            .fill(&mut seed)
            .map_err(|_| anyhow::anyhow!("CSPRNG failed generating Ed25519 key"))?;
        let encoded = B64.encode(seed);
        secrets.try_set(ED25519_SECRET_KEY, &encoded)?;
        encoded
    };

    let bytes = B64.decode(raw_b64.trim())?;
    let arr: [u8; 32] = bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("invalid stored ed25519 key length"))?;
    let sk = Ed25519KeyPair::from_seed_unchecked(&arr)
        .map_err(|_| anyhow::anyhow!("invalid stored ed25519 key"))?;
    let pk_b64 = B64.encode(sk.public_key().as_ref());
    Ok((sk, pk_b64))
}

// Version the transport locally; the shared PeerWireFrame and all public Rust
// interfaces remain unchanged. V1 peers fail closed instead of downgrading.
const PEER_PROTOCOL: u8 = 2;

#[derive(serde::Serialize, serde::Deserialize)]
struct HandshakeFrame {
    #[serde(default)]
    protocol: u8,
    #[serde(flatten)]
    frame: PeerWireFrame,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_nonce: Option<String>,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SignedFrame {
    sequence: u64,
    // Sign exact bytes, not a JSON value that different parsers may normalize.
    payload: String,
    signature: String,
}

fn handshake_binding(
    challenge: &PeerWireFrame,
    auth: &PeerWireFrame,
    client_nonce: &str,
) -> anyhow::Result<[u8; 32]> {
    let PeerWireFrame::Challenge {
        nonce,
        node_id: server_id,
        hostname: server_host,
        public_key: server_pk,
    } = challenge
    else {
        anyhow::bail!("expected challenge");
    };
    let PeerWireFrame::Auth {
        node_id: client_id,
        hostname: client_host,
        public_key: client_pk,
        pair_code,
        ..
    } = auth
    else {
        anyhow::bail!("expected auth");
    };
    anyhow::ensure!(
        !nonce.is_empty() && nonce.len() <= 128 && !client_id.is_empty() && !server_id.is_empty(),
        "invalid peer handshake identity/nonce"
    );
    uuid::Uuid::parse_str(client_nonce).map_err(|_| anyhow::anyhow!("invalid client nonce"))?;
    let bytes = serde_json::to_vec(&(
        "lian-peer-v2",
        nonce,
        client_nonce,
        server_id,
        server_host,
        server_pk,
        client_id,
        client_host,
        client_pk,
        pair_code,
    ))?;
    Ok(ring::digest::digest(&ring::digest::SHA256, &bytes)
        .as_ref()
        .try_into()
        .unwrap())
}

fn signed_message(binding: &[u8; 32], direction: &str, sequence: u64, payload: &str) -> Vec<u8> {
    let mut message = b"lian-peer-v2-signed\0".to_vec();
    message.extend_from_slice(binding);
    message.extend_from_slice(direction.as_bytes());
    message.push(0);
    message.extend_from_slice(&sequence.to_be_bytes());
    message.extend_from_slice(payload.as_bytes());
    message
}

fn verify_bytes(public_key: &str, message: &[u8], signature: &str) -> bool {
    let Ok(key) = B64.decode(public_key) else {
        return false;
    };
    let Ok(sig) = B64.decode(signature) else {
        return false;
    };
    key.len() == 32
        && sig.len() == 64
        && UnparsedPublicKey::new(&ED25519, key)
            .verify(message, &sig)
            .is_ok()
}

struct SessionTx {
    binding: [u8; 32],
    direction: &'static str,
    sequence: u64,
}

impl SessionTx {
    fn encode(&mut self, key: &Ed25519KeyPair, frame: &PeerWireFrame) -> anyhow::Result<String> {
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("peer sequence exhausted"))?;
        let payload = serde_json::to_string(frame)?;
        let signature = B64.encode(
            key.sign(&signed_message(
                &self.binding,
                self.direction,
                self.sequence,
                &payload,
            ))
            .as_ref(),
        );
        Ok(serde_json::to_string(&SignedFrame {
            sequence: self.sequence,
            payload,
            signature,
        })?)
    }
}

struct SessionRx {
    binding: [u8; 32],
    direction: &'static str,
    public_key: String,
    sequence: u64,
}

impl SessionRx {
    fn decode(&mut self, text: &str) -> anyhow::Result<PeerWireFrame> {
        let signed: SignedFrame = serde_json::from_str(text)?;
        anyhow::ensure!(
            self.sequence.checked_add(1) == Some(signed.sequence),
            "replayed or out-of-order peer frame"
        );
        anyhow::ensure!(
            verify_bytes(
                &self.public_key,
                &signed_message(
                    &self.binding,
                    self.direction,
                    signed.sequence,
                    &signed.payload
                ),
                &signed.signature
            ),
            "invalid peer frame signature"
        );
        let frame = serde_json::from_str(&signed.payload)?;
        self.sequence = signed.sequence;
        Ok(frame)
    }
}

fn clear_remote_tasks(state: &AppState, owner: &str) {
    let ids: Vec<_> = state
        .tasks
        .iter()
        .filter(|task| task.node_id == owner)
        .map(|task| task.id.clone())
        .collect();
    for id in ids {
        state.remove_remote_task(&id, owner);
    }
}

struct PeerWsGuard {
    state: Arc<AppState>,
    peer_node_id: String,
    token: CancelToken,
}

impl Drop for PeerWsGuard {
    fn drop(&mut self) {
        self.token.cancel();
        self.state.prune_cancelled_peer_ws(&self.peer_node_id);
    }
}

/// Inbound peer WebSocket server handler (`/v1/peer/ws`) with Ed25519 challenge-response auth.
pub async fn handle_inbound_peer_ws(socket: WebSocket, state: Arc<AppState>) {
    let (mut sender, mut receiver) = socket.split();

    let nonce = format!("{}-{}", uuid::Uuid::new_v4().simple(), now_ms());
    let challenge = PeerWireFrame::Challenge {
        nonce: nonce.clone(),
        node_id: state.node.node_id.clone(),
        hostname: state.node.hostname.clone(),
        public_key: state.public_key.clone(),
    };
    let hello = HandshakeFrame {
        protocol: PEER_PROTOCOL,
        frame: challenge.clone(),
        client_nonce: None,
    };
    let Ok(text) = serde_json::to_string(&hello) else {
        return;
    };
    if sender.send(AxumMsg::Text(text.into())).await.is_err() {
        return;
    }

    let auth_frame = tokio::time::timeout(Duration::from_secs(8), receiver.next()).await;
    let auth = match auth_frame {
        Ok(Some(Ok(AxumMsg::Text(txt)))) => serde_json::from_str::<HandshakeFrame>(&txt).ok(),
        _ => None,
    };
    let Some(auth) =
        auth.filter(|auth| auth.protocol == PEER_PROTOCOL && auth.client_nonce.is_some())
    else {
        let _ = send_axum(
            &mut sender,
            &PeerWireFrame::AuthResult {
                ok: false,
                permission: PeerPermission::Read,
                error: Some(
                    "mutual authentication protocol v2 required; upgrade both peers".into(),
                ),
            },
        )
        .await;
        return;
    };
    let Ok(binding) = handshake_binding(
        &challenge,
        &auth.frame,
        auth.client_nonce.as_deref().unwrap(),
    ) else {
        return;
    };
    let PeerWireFrame::Auth {
        node_id: peer_node_id,
        hostname: peer_hostname,
        public_key: peer_pubkey,
        signature: peer_sig,
        pair_code,
    } = auth.frame
    else {
        return;
    };
    if peer_node_id == state.node.node_id {
        return;
    }

    if !verify_bytes(
        &peer_pubkey,
        &signed_message(&binding, "client-auth", 0, ""),
        &peer_sig,
    ) {
        warn!(
            "Rejected peer `{}`: invalid Ed25519 signature",
            peer_hostname
        );
        let _ = send_axum(
            &mut sender,
            &PeerWireFrame::AuthResult {
                ok: false,
                permission: PeerPermission::Read,
                error: Some("invalid Ed25519 signature".into()),
            },
        )
        .await;
        return;
    }

    // Pairing, trust checks and registration are atomic with respect to revocation.
    // Never hold the gate across network I/O.
    let (granted_permission, peer_cancel) = {
        let _auth_guard = state
            .peer_auth_gate
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let permission = if let Some(tp) = state.trusted_peers.get(&peer_node_id) {
            if tp.public_key == peer_pubkey {
                Some(tp.permission)
            } else {
                None
            }
        } else if pair_code
            .as_deref()
            .map(|code| constant_time_eq(code, &state.current_pair_code()))
            .unwrap_or(false)
        {
            // First-time pairing: default to Action (never Admin!)
            let tp = TrustedPeer {
                node_id: peer_node_id.clone(),
                hostname: peer_hostname.clone(),
                public_key: peer_pubkey.clone(),
                permission: PeerPermission::Action,
                paired_at: now_ms(),
            };
            if state.save_trusted_peer(tp).is_ok() {
                info!(
                    "Paired new inbound peer `{}` ({}) with permission=action",
                    peer_hostname, peer_node_id
                );
                Some(PeerPermission::Action)
            } else {
                None
            }
        } else {
            None
        };
        let cancel = permission.map(|_| state.register_peer_ws(&peer_node_id));
        (permission, cancel)
    };

    let initial_permission = match granted_permission {
        Some(p) => p,
        None => {
            warn!(
                "Rejected unauthorized peer `{}` ({})",
                peer_hostname, peer_node_id
            );
            let _ = send_axum(
                &mut sender,
                &PeerWireFrame::AuthResult {
                    ok: false,
                    permission: PeerPermission::Read,
                    error: Some("unauthorized peer (invalid or missing pair_code)".into()),
                },
            )
            .await;
            return;
        }
    };

    let Some(peer_cancel) = peer_cancel else {
        return;
    };
    let mut cancel = peer_cancel.clone();
    let _ws_guard = PeerWsGuard {
        state: Arc::clone(&state),
        peer_node_id: peer_node_id.clone(),
        token: peer_cancel.clone(),
    };

    // Guard against a concurrent revocation racing between auth verification and registration.
    if !state
        .trusted_peers
        .get(&peer_node_id)
        .map(|tp| tp.public_key == peer_pubkey)
        .unwrap_or(false)
    {
        return;
    }

    // The signed result proves server private-key possession over BOTH nonces
    // and identities, and authenticates the granted permission as well.
    let mut session_tx = SessionTx {
        binding,
        direction: "server-to-client",
        sequence: 0,
    };
    let mut session_rx = SessionRx {
        binding,
        direction: "client-to-server",
        public_key: peer_pubkey.clone(),
        sequence: 0,
    };
    let auth_result = PeerWireFrame::AuthResult {
        ok: true,
        permission: initial_permission,
        error: None,
    };
    tokio::select! {
        biased;
        _ = cancel.cancelled() => return,
        result = send_axum_authenticated(&mut sender, &state.signing_key, &mut session_tx, &auth_result) => {
            if result.is_err() {
                return;
            }
        }
    }

    // Send local-only snapshot (never re-broadcast remote peers to avoid mesh loops)
    let snap = PeerWireFrame::Snapshot {
        node: state.node.clone(),
        tasks: state.snapshot_local_tasks(),
        boards: state.snapshot_boards(),
    };
    tokio::select! {
        biased;
        _ = cancel.cancelled() => return,
        result = send_axum_authenticated(&mut sender, &state.signing_key, &mut session_tx, &snap) => {
            if result.is_err() {
                return;
            }
        }
    }

    let (out_tx, mut out_rx) = mpsc::channel::<PeerWireFrame>(128);
    let mut rx = state.tx.subscribe();
    let local_node_id = state.node.node_id.clone();
    let fwd_tx = out_tx.clone();
    let fwd_state = Arc::clone(&state);
    let mut fwd_cancel = peer_cancel.clone();
    let fwd_peer_id = peer_node_id.clone();
    let fwd_peer_pk = peer_pubkey.clone();

    let forward_local = tokio::spawn(async move {
        loop {
            let recv_res = tokio::select! {
                biased;
                _ = fwd_cancel.cancelled() => break,
                res = rx.recv() => res,
            };
            let still_trusted = fwd_state
                .trusted_peers
                .get(&fwd_peer_id)
                .map(|tp| tp.public_key == fwd_peer_pk)
                .unwrap_or(false);
            if !still_trusted {
                break;
            }
            match recv_res {
                Ok(frame) => {
                    let wire = match frame {
                        WsServerFrame::TaskUpsert { task } if task.node_id == local_node_id => {
                            Some(PeerWireFrame::TaskUpsert { task })
                        }
                        WsServerFrame::TaskRemove { id } => Some(PeerWireFrame::TaskRemove { id }),
                        WsServerFrame::BoardUpdated { board } => {
                            Some(PeerWireFrame::BoardUpdated { board })
                        }
                        _ => None,
                    };
                    if let Some(w) = wire {
                        if fwd_tx.send(w).await.is_err() {
                            break;
                        }
                    }
                }
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    debug!(
                        "Inbound peer broadcast lagged by {} frames; resyncing local snapshot",
                        skipped
                    );
                    let resync = PeerWireFrame::Snapshot {
                        node: fwd_state.node.clone(),
                        tasks: fwd_state.snapshot_local_tasks(),
                        boards: fwd_state.snapshot_boards(),
                    };
                    if fwd_tx.send(resync).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let mut writer_cancel = peer_cancel.clone();
    let writer_state = Arc::clone(&state);
    let mut writer = tokio::spawn(async move {
        loop {
            tokio::select! {
                biased;
                _ = writer_cancel.cancelled() => {
                    let _ = sender.send(AxumMsg::Close(None)).await;
                    break;
                }
                maybe_frame = out_rx.recv() => {
                    match maybe_frame {
                        Some(frame) => {
                            if send_axum_authenticated(&mut sender, &writer_state.signing_key, &mut session_tx, &frame).await.is_err() {
                                break;
                            }
                        }
                        None => break,
                    }
                }
            }
        }
    });

    // Handle inbound peer commands with live permission enforcement and immediate revocation disconnect
    let mut reader_cancel = peer_cancel.clone();
    loop {
        let next_msg = tokio::select! {
            biased;
            _ = reader_cancel.cancelled() => {
                info!(
                    "Disconnecting revoked inbound peer `{}` ({})",
                    peer_hostname, peer_node_id
                );
                break;
            }
            msg = receiver.next() => msg,
        };
        let Some(Ok(msg)) = next_msg else {
            break;
        };
        if let AxumMsg::Text(txt) = msg {
            let frame = match session_rx.decode(&txt) {
                Ok(frame) => frame,
                Err(error) => {
                    warn!("Rejected unauthenticated inbound peer frame: {error}");
                    break;
                }
            };
            {
                match frame {
                    PeerWireFrame::InvokeAction {
                        request_id,
                        task_id,
                        action_id,
                    } => {
                        let live_perm = state
                            .trusted_peers
                            .get(&peer_node_id)
                            .filter(|tp| tp.public_key == peer_pubkey)
                            .map(|tp| tp.permission);
                        let action_label = format!("invoke_action:{action_id}");
                        let (ok, message) = match live_perm {
                            Some(p) if p.allows(PeerPermission::Action) => {
                                state.record_audit(
                                    &peer_node_id,
                                    &action_label,
                                    &task_id,
                                    true,
                                    "allowed",
                                );
                                let res =
                                    actions::invoke_action(&state, &task_id, &action_id).await;
                                (res.ok, res.message)
                            }
                            _ => {
                                state.record_audit(
                                    &peer_node_id,
                                    &action_label,
                                    &task_id,
                                    false,
                                    "revoked or insufficient permission",
                                );
                                (false, "permission revoked or insufficient".to_string())
                            }
                        };
                        debug!(
                            "Inbound peer action req={} ok={} msg={}",
                            request_id, ok, message
                        );
                        let _ = out_tx
                            .send(PeerWireFrame::ActionResult {
                                request_id,
                                ok,
                                message,
                            })
                            .await;
                    }
                    PeerWireFrame::TriggerRefresh { source_id } => {
                        let live_perm = state
                            .trusted_peers
                            .get(&peer_node_id)
                            .filter(|tp| tp.public_key == peer_pubkey)
                            .map(|tp| tp.permission);
                        match live_perm {
                            Some(p) if p.allows(PeerPermission::Action) => {
                                state.record_audit(
                                    &peer_node_id,
                                    "trigger_refresh",
                                    &source_id,
                                    true,
                                    "allowed",
                                );
                                if let Some(src) = state.sources.get(&source_id).map(|s| s.clone())
                                {
                                    let st = Arc::clone(&state);
                                    tokio::spawn(async move {
                                        collectors::run_source_once(&st, &src).await;
                                    });
                                } else {
                                    let st = Arc::clone(&state);
                                    let sid = source_id.clone();
                                    tokio::spawn(async move {
                                        let _ = st.plugins.send_refresh(&sid).await;
                                    });
                                }
                            }
                            _ => {
                                state.record_audit(
                                    &peer_node_id,
                                    "trigger_refresh",
                                    &source_id,
                                    false,
                                    "revoked or insufficient permission",
                                );
                                let _ = out_tx
                                    .send(PeerWireFrame::ActionResult {
                                        request_id: format!("trigger_refresh:{source_id}"),
                                        ok: false,
                                        message: "permission revoked or insufficient".into(),
                                    })
                                    .await;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    forward_local.abort();
    drop(out_tx);
    if tokio::time::timeout(Duration::from_millis(200), &mut writer)
        .await
        .is_err()
    {
        writer.abort();
    }
    debug!("Inbound peer `{}` disconnected", peer_hostname);
}

async fn send_axum_authenticated(
    sender: &mut futures_util::stream::SplitSink<WebSocket, AxumMsg>,
    key: &Ed25519KeyPair,
    session: &mut SessionTx,
    frame: &PeerWireFrame,
) -> Result<(), ()> {
    let text = session.encode(key, frame).map_err(|_| ())?;
    sender
        .send(AxumMsg::Text(text.into()))
        .await
        .map_err(|_| ())
}

async fn send_axum(
    sender: &mut futures_util::stream::SplitSink<WebSocket, AxumMsg>,
    frame: &PeerWireFrame,
) -> Result<(), ()> {
    let txt = serde_json::to_string(frame).map_err(|_| ())?;
    sender.send(AxumMsg::Text(txt.into())).await.map_err(|_| ())
}

/// Spawn persistent auto-reconnecting outbound peer connectors for all enabled peers.
pub fn spawn_all_peers(state: &Arc<AppState>) {
    let peers: Vec<PeerConfig> = state
        .peers
        .iter()
        .filter(|e| e.value().enabled)
        .map(|e| e.value().clone())
        .collect();
    for peer in peers {
        spawn_peer_connector(Arc::clone(state), peer);
    }
}

pub fn spawn_peer_connector(state: Arc<AppState>, peer: PeerConfig) {
    let peer_id = peer.id.clone();
    stop_peer_connector(&state, &peer_id);

    let st = Arc::clone(&state);
    let task_peer_id = peer_id.clone();
    let handle = tokio::spawn(async move {
        let mut backoff = 1u64;
        loop {
            let latest = match st.peers.get(&task_peer_id) {
                Some(p) if p.enabled => p.clone(),
                _ => break,
            };

            let mut ssh_child: Option<tokio::process::Child> = None;
            let ws_url = if latest.transport == PeerTransport::SshTunnel {
                match start_ssh_tunnel(&latest).await {
                    Ok((child, local_port)) => {
                        ssh_child = Some(child);
                        format!("ws://127.0.0.1:{local_port}/v1/peer/ws")
                    }
                    Err(e) => {
                        warn!("SSH tunnel for peer `{}` failed: {}", latest.name, e);
                        tokio::time::sleep(Duration::from_secs(backoff)).await;
                        backoff = (backoff * 2).min(30);
                        continue;
                    }
                }
            } else {
                normalize_peer_ws_url(&latest.address)
            };

            match connect_and_sync_peer(&st, &latest, &ws_url).await {
                Ok(()) => {
                    backoff = 1;
                }
                Err(e) => {
                    debug!("Peer `{}` ({}) disconnected: {}", latest.name, ws_url, e);
                }
            }

            if let Some(mut child) = ssh_child {
                let _ = child.kill().await;
                let _ = child.wait().await;
            }

            tokio::time::sleep(Duration::from_secs(backoff)).await;
            backoff = (backoff * 2).min(30);
        }
    });

    state.peer_tasks.insert(peer_id, handle.abort_handle());
}

pub fn stop_peer_connector(state: &AppState, peer_id: &str) {
    if let Some((_, abort)) = state.peer_tasks.remove(peer_id) {
        abort.abort();
    }
}

async fn start_ssh_tunnel(peer: &PeerConfig) -> anyhow::Result<(tokio::process::Child, u16)> {
    let ssh_target = peer
        .ssh_target
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("missing ssh_target for ssh_tunnel peer"))?;
    let remote_port = peer.ssh_remote_port.unwrap_or(lian_core::DEFAULT_PORT);

    // Reserve an ephemeral free loopback port
    let probe = std::net::TcpListener::bind("127.0.0.1:0")?;
    let local_port = probe.local_addr()?.port();
    drop(probe);

    let forward = format!("127.0.0.1:{local_port}:127.0.0.1:{remote_port}");
    let child = Command::new("ssh")
        .args([
            "-N",
            "-o",
            "BatchMode=yes",
            "-o",
            "ExitOnForwardFailure=yes",
            "-o",
            "ServerAliveInterval=15",
            "-L",
            &forward,
            ssh_target,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;

    // Give SSH up to 3s to open the local forwarding port
    for _ in 0..15 {
        if tokio::net::TcpStream::connect(("127.0.0.1", local_port))
            .await
            .is_ok()
        {
            return Ok((child, local_port));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    anyhow::bail!("SSH tunnel did not open local port {local_port} in time")
}

async fn connect_and_sync_peer(
    state: &Arc<AppState>,
    peer: &PeerConfig,
    ws_url: &str,
) -> anyhow::Result<()> {
    let (ws_stream, _) = tokio_tungstenite::connect_async(ws_url).await?;
    let (mut sink, mut stream) = ws_stream.split();

    // 1. Expect Challenge
    let first = tokio::time::timeout(Duration::from_secs(6), stream.next())
        .await?
        .ok_or_else(|| anyhow::anyhow!("peer closed before challenge"))??;

    let challenge = match first {
        TungMsg::Text(txt) => serde_json::from_str::<HandshakeFrame>(&txt)?,
        _ => anyhow::bail!("non-text challenge frame"),
    };
    anyhow::ensure!(
        challenge.protocol == PEER_PROTOCOL,
        "peer requires upgrade to mutual authentication protocol v2 (no insecure fallback)"
    );
    let PeerWireFrame::Challenge {
        node_id: remote_node_id,
        hostname: remote_hostname,
        public_key: remote_pubkey,
        ..
    } = &challenge.frame
    else {
        anyhow::bail!("unexpected first frame from peer");
    };
    let (remote_node_id, remote_hostname, remote_pubkey) = (
        remote_node_id.clone(),
        remote_hostname.clone(),
        remote_pubkey.clone(),
    );

    if remote_node_id == state.node.node_id {
        anyhow::bail!("refusing to peer with self");
    }

    // Pinning check: if peer config specified a public_key, enforce exact match!
    if let Some(ref expected_pk) = peer.public_key {
        if !expected_pk.trim().is_empty() && expected_pk.trim() != remote_pubkey {
            anyhow::bail!("Ed25519 public key mismatch for peer {}", peer.name);
        }
    }

    // 2. Sign a transcript binding both fresh nonces and both Ed25519 identities.
    let client_nonce = uuid::Uuid::new_v4().to_string();
    let mut auth = PeerWireFrame::Auth {
        node_id: state.node.node_id.clone(),
        hostname: state.node.hostname.clone(),
        public_key: state.public_key.clone(),
        signature: String::new(),
        pair_code: peer.pair_code.clone(),
    };
    let binding = handshake_binding(&challenge.frame, &auth, &client_nonce)?;
    if let PeerWireFrame::Auth { signature, .. } = &mut auth {
        *signature = B64.encode(
            state
                .signing_key
                .sign(&signed_message(&binding, "client-auth", 0, ""))
                .as_ref(),
        );
    }
    let auth = HandshakeFrame {
        protocol: PEER_PROTOCOL,
        frame: auth,
        client_nonce: Some(client_nonce),
    };
    sink.send(TungMsg::Text(serde_json::to_string(&auth)?.into()))
        .await?;
    let mut session_rx = SessionRx {
        binding,
        direction: "server-to-client",
        public_key: remote_pubkey.clone(),
        sequence: 0,
    };
    let mut session_tx = SessionTx {
        binding,
        direction: "client-to-server",
        sequence: 0,
    };

    // 3. Expect AuthResult
    let second = tokio::time::timeout(Duration::from_secs(6), stream.next())
        .await?
        .ok_or_else(|| anyhow::anyhow!("peer closed before auth_result"))??;

    let granted_permission = match second {
        TungMsg::Text(txt) => match session_rx
            .decode(&txt)
            .map_err(|error| anyhow::anyhow!("peer failed server possession proof: {error}"))?
        {
            PeerWireFrame::AuthResult {
                ok: true,
                permission,
                ..
            } => permission,
            PeerWireFrame::AuthResult {
                ok: false, error, ..
            } => {
                anyhow::bail!(
                    "peer auth rejected: {}",
                    error.unwrap_or_else(|| "unauthorized".into())
                );
            }
            _ => anyhow::bail!("unexpected frame awaiting auth_result"),
        },
        _ => anyhow::bail!("non-text auth_result frame"),
    };

    // Pin discovered pubkey back to peer config if not pinned yet
    if peer
        .public_key
        .as_deref()
        .is_none_or(|key| key.trim().is_empty())
    {
        let mut updated = peer.clone();
        updated.public_key = Some(remote_pubkey.clone());
        state.save_peer_metadata_only(updated)?;
    }

    info!(
        "Connected to remote peer `{}` (node={}, perm={:?})",
        remote_hostname, remote_node_id, granted_permission
    );

    let (cmd_tx, mut cmd_rx) = mpsc::channel::<PeerWireFrame>(64);
    state.peer_senders.insert(remote_node_id.clone(), cmd_tx);

    let writer_state = Arc::clone(state);
    let writer = tokio::spawn(async move {
        while let Some(frame) = cmd_rx.recv().await {
            if let Ok(txt) = session_tx.encode(&writer_state.signing_key, &frame) {
                if sink.send(TungMsg::Text(txt.into())).await.is_err() {
                    break;
                }
            }
        }
    });

    // Track remote task IDs so we clean up cleanly if disconnected
    while let Some(Ok(msg)) = stream.next().await {
        if let TungMsg::Text(txt) = msg {
            let frame = match session_rx.decode(&txt) {
                Ok(frame) => frame,
                Err(error) => {
                    warn!("Rejected unauthenticated outbound peer frame: {error}");
                    break;
                }
            };
            {
                match frame {
                    PeerWireFrame::Snapshot {
                        mut node,
                        tasks,
                        boards,
                    } => {
                        if node.node_id != remote_node_id {
                            warn!("Rejected peer snapshot with mismatched node identity");
                            break;
                        }
                        node.online = true;
                        node.is_local = false;
                        node.address = Some(peer.address.clone());
                        node.permission = granted_permission;
                        state
                            .remote_nodes
                            .insert(remote_node_id.clone(), node.clone());
                        state.remote_boards.insert(remote_node_id.clone(), boards);

                        // Replace old tasks from this remote node
                        clear_remote_tasks(state, &remote_node_id);
                        for mut t in tasks {
                            t.node_id = remote_node_id.clone();
                            let node_tag = format!("node:{}", node.hostname);
                            if !t.tags.contains(&node_tag) {
                                t.tags.push(node_tag);
                            }
                            if !state.upsert_remote_task(t, &remote_node_id) {
                                warn!("Rejected peer task ID owned by local/different node");
                            }
                        }
                        state.broadcast_nodes();
                    }
                    PeerWireFrame::TaskUpsert { mut task } => {
                        task.node_id = remote_node_id.clone();
                        let node_tag = format!("node:{remote_hostname}");
                        if !task.tags.contains(&node_tag) {
                            task.tags.push(node_tag);
                        }
                        if !state.upsert_remote_task(task, &remote_node_id) {
                            warn!("Rejected peer task ID owned by local/different node");
                        }
                    }
                    PeerWireFrame::TaskRemove { id } => {
                        state.remove_remote_task(&id, &remote_node_id);
                    }
                    PeerWireFrame::BoardUpdated { board } => {
                        state
                            .remote_boards
                            .entry(remote_node_id.clone())
                            .and_modify(|list| {
                                if let Some(b) = list.iter_mut().find(|x| x.id == board.id) {
                                    *b = board.clone();
                                } else {
                                    list.push(board.clone());
                                }
                            })
                            .or_insert_with(|| vec![board]);
                    }
                    PeerWireFrame::ActionResult {
                        request_id,
                        ok,
                        message,
                    } => {
                        if let Some((_, tx)) = state.pending_remote_actions.remove(&request_id) {
                            let _ = tx.send((ok, message));
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    writer.abort();
    state.peer_senders.remove(&remote_node_id);
    if let Some(mut rn) = state.remote_nodes.get_mut(&remote_node_id) {
        rn.online = false;
    }
    clear_remote_tasks(state, &remote_node_id);
    state.broadcast_nodes();
    Ok(())
}

pub async fn forward_action(
    state: &AppState,
    remote_node_id: &str,
    task_id: &str,
    action_id: &str,
) -> ActionResult {
    let tx = match state.peer_senders.get(remote_node_id) {
        Some(s) => s.clone(),
        None => {
            return ActionResult {
                ok: false,
                task_id: task_id.into(),
                action_id: action_id.into(),
                message: format!("Remote node `{remote_node_id}` is offline"),
            };
        }
    };

    let req_id = uuid::Uuid::new_v4().to_string();
    let (res_tx, res_rx) = oneshot::channel();
    state.pending_remote_actions.insert(req_id.clone(), res_tx);

    let send_ok = tx
        .send(PeerWireFrame::InvokeAction {
            request_id: req_id.clone(),
            task_id: task_id.to_string(),
            action_id: action_id.to_string(),
        })
        .await
        .is_ok();

    if !send_ok {
        state.pending_remote_actions.remove(&req_id);
        return ActionResult {
            ok: false,
            task_id: task_id.into(),
            action_id: action_id.into(),
            message: "Failed to forward action to remote node".into(),
        };
    }

    match tokio::time::timeout(Duration::from_secs(5), res_rx).await {
        Ok(Ok((ok, message))) => ActionResult {
            ok,
            task_id: task_id.into(),
            action_id: action_id.into(),
            message,
        },
        _ => {
            state.pending_remote_actions.remove(&req_id);
            ActionResult {
                ok: false,
                task_id: task_id.into(),
                action_id: action_id.into(),
                message: "Timed out waiting for remote node response".into(),
            }
        }
    }
}

pub fn normalize_peer_ws_url(addr: &str) -> String {
    let trimmed = addr.trim().trim_end_matches('/');
    let base = if trimmed.starts_with("ws://") || trimmed.starts_with("wss://") {
        trimmed.to_string()
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{rest}")
    } else {
        format!("ws://{trimmed}")
    };
    if base.ends_with("/v1/peer/ws") {
        base
    } else {
        format!("{base}/v1/peer/ws")
    }
}

/// Optional LAN UDP discovery beacon (port 47292). Silently no-ops if restricted.
pub fn spawn_lan_beacon(state: Arc<AppState>, port: u16) {
    if std::env::var("LIAN_NO_DISCOVERY").ok().as_deref() == Some("1") {
        return;
    }
    tokio::spawn(async move {
        let sock = match UdpSocket::bind("0.0.0.0:0") {
            Ok(s) => s,
            Err(_) => return,
        };
        let _ = sock.set_broadcast(true);
        let target: SocketAddr = format!("255.255.255.255:{DISCOVERY_PORT}").parse().unwrap();

        let payload = serde_json::json!({
            "magic": "lian-v1",
            "node_id": state.node.node_id,
            "hostname": state.node.hostname,
            "os": state.node.os,
            "port": port,
            "public_key": state.public_key,
        })
        .to_string();

        loop {
            let _ = sock.send_to(payload.as_bytes(), target);
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });
}

/// Listen briefly on UDP 47292 to discover LAN Lian peers.
pub fn discover_lan_peers(wait_ms: u64) -> Vec<DiscoveredPeer> {
    let mut found = std::collections::HashMap::<String, DiscoveredPeer>::new();
    let sock = match UdpSocket::bind(format!("0.0.0.0:{DISCOVERY_PORT}")) {
        Ok(s) => s,
        Err(_) => return vec![],
    };
    let _ = sock.set_read_timeout(Some(Duration::from_millis(250)));

    let deadline = std::time::Instant::now() + Duration::from_millis(wait_ms.min(5000));
    let mut buf = [0u8; 2048];

    while std::time::Instant::now() < deadline {
        if let Ok((n, src)) = sock.recv_from(&mut buf) {
            if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&buf[..n]) {
                if v.get("magic").and_then(|m| m.as_str()) == Some("lian-v1") {
                    let node_id = v.get("node_id").and_then(|x| x.as_str()).unwrap_or("");
                    let hostname = v.get("hostname").and_then(|x| x.as_str()).unwrap_or("peer");
                    let os = v.get("os").and_then(|x| x.as_str()).unwrap_or("unknown");
                    let port = v
                        .get("port")
                        .and_then(|x| x.as_u64())
                        .unwrap_or(lian_core::DEFAULT_PORT as u64);
                    let pk = v.get("public_key").and_then(|x| x.as_str()).unwrap_or("");
                    if !node_id.is_empty() {
                        found.insert(
                            node_id.to_string(),
                            DiscoveredPeer {
                                node_id: node_id.to_string(),
                                hostname: hostname.to_string(),
                                os: os.to_string(),
                                address: format!("http://{}:{port}", src.ip()),
                                public_key: pk.to_string(),
                            },
                        );
                    }
                }
            }
        }
    }

    found.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutual_session_authentication_rejects_forgery_replay_and_cross_session_frames() {
        let server = Ed25519KeyPair::from_seed_unchecked(&[1; 32]).unwrap();
        let client = Ed25519KeyPair::from_seed_unchecked(&[2; 32]).unwrap();
        let server_pk = B64.encode(server.public_key().as_ref());
        let challenge = PeerWireFrame::Challenge {
            nonce: "server-nonce".into(),
            node_id: "server".into(),
            hostname: "server".into(),
            public_key: server_pk.clone(),
        };
        let auth = PeerWireFrame::Auth {
            node_id: "client".into(),
            hostname: "client".into(),
            public_key: B64.encode(client.public_key().as_ref()),
            signature: String::new(),
            pair_code: None,
        };
        let nonce = uuid::Uuid::new_v4().to_string();
        let binding = handshake_binding(&challenge, &auth, &nonce).unwrap();
        let client_proof = B64.encode(
            client
                .sign(&signed_message(&binding, "client-auth", 0, ""))
                .as_ref(),
        );
        assert!(verify_bytes(
            &B64.encode(client.public_key().as_ref()),
            &signed_message(&binding, "client-auth", 0, ""),
            &client_proof
        ));
        let mut tx = SessionTx {
            binding,
            direction: "server-to-client",
            sequence: 0,
        };
        let mut rx = SessionRx {
            binding,
            direction: "server-to-client",
            public_key: server_pk,
            sequence: 0,
        };
        let result = PeerWireFrame::AuthResult {
            ok: true,
            permission: PeerPermission::Action,
            error: None,
        };
        let text = tx.encode(&server, &result).unwrap();
        assert!(rx.decode(&serde_json::to_string(&result).unwrap()).is_err());
        let mut forged: SignedFrame = serde_json::from_str(&text).unwrap();
        forged.payload = serde_json::to_string(&PeerWireFrame::TriggerRefresh {
            source_id: "evil".into(),
        })
        .unwrap();
        assert!(rx.decode(&serde_json::to_string(&forged).unwrap()).is_err());
        assert!(matches!(
            rx.decode(&text).unwrap(),
            PeerWireFrame::AuthResult { ok: true, .. }
        ));
        assert!(rx.decode(&text).is_err());
        let next = tx
            .encode(&server, &PeerWireFrame::TaskRemove { id: "task".into() })
            .unwrap();
        rx.direction = "client-to-server";
        assert!(rx.decode(&next).is_err());
        rx.direction = "server-to-client";
        let original_binding = rx.binding;
        rx.binding =
            handshake_binding(&challenge, &auth, &uuid::Uuid::new_v4().to_string()).unwrap();
        assert!(rx.decode(&next).is_err());
        rx.binding = original_binding;
        assert!(matches!(
            rx.decode(&next).unwrap(),
            PeerWireFrame::TaskRemove { .. }
        ));
        // A server claiming the pinned key but signing with a different private
        // key cannot prove possession, even if it echoes the correct nonce.
        let forged = tx.encode(&client, &result).unwrap();
        assert!(rx.decode(&forged).is_err());
    }
}
