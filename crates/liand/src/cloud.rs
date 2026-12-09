use std::collections::HashSet;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::{Context, Result};
use dashmap::DashSet;
use futures_util::{SinkExt, StreamExt};
use lian_core::{
    now_ms, ActionResult, BoardConfig, BoardLayout, CloudAuthRequest, CloudSession, CloudStatus,
    CloudTaskSummary, LianWebConfig, NodeInfo, PeerPermission, TaskItem, TaskSeverity, TaskStatus,
    WebMode, WsServerFrame,
};
use serde_json::{json, Value};
use tokio::sync::{mpsc, Mutex};
use tokio_tungstenite::tungstenite::Message as TungMsg;
use tracing::{debug, info, warn};

use crate::actions;
use crate::db::Db;
use crate::state::AppState;

const META_CLOUD_SESSION: &str = "cloud_session";

pub struct CloudBridge {
    session: RwLock<Option<CloudSession>>,
    status: RwLock<CloudStatus>,
    rt_outbound: RwLock<Option<mpsc::UnboundedSender<Value>>>,
    dirty_boards: DashSet<String>,
    cloud_applied_boards: DashSet<String>,
    handles: Mutex<Vec<tokio::task::AbortHandle>>,
    http: reqwest::Client,
}

impl CloudBridge {
    pub fn load(db: &Db) -> Self {
        let env_url = std::env::var("LIAN_SUPABASE_URL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_default();

        let saved_session: Option<CloudSession> = db
            .get_meta(META_CLOUD_SESSION)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str(&raw).ok());

        let status = match &saved_session {
            Some(s) => CloudStatus {
                enabled: true,
                authenticated: true,
                realtime_connected: false,
                supabase_url: s.supabase_url.clone(),
                cloud_web_url: s.cloud_web_url.clone(),
                user_id: Some(s.user_id.clone()),
                email: Some(s.email.clone()),
                last_sync_at: None,
                last_error: None,
                cloud_node_count: 0,
                include_raw: s.include_raw,
            },
            None => CloudStatus {
                supabase_url: env_url,
                cloud_web_url: std::env::var("LIAN_CLOUD_WEB_URL")
                    .ok()
                    .filter(|s| !s.trim().is_empty()),
                ..CloudStatus::default()
            },
        };

        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .expect("reqwest client");

        Self {
            session: RwLock::new(saved_session),
            status: RwLock::new(status),
            rt_outbound: RwLock::new(None),
            dirty_boards: DashSet::new(),
            cloud_applied_boards: DashSet::new(),
            handles: Mutex::new(Vec::new()),
            http,
        }
    }

    pub fn status(&self) -> CloudStatus {
        self.status.read().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn is_authenticated(&self) -> bool {
        self.session
            .read()
            .map(|s| s.is_some())
            .unwrap_or(false)
    }

    /// Dispatch an action to a cloud-connected remote node via Realtime Broadcast + durable queue.
    pub async fn dispatch_remote_action(
        &self,
        state: &Arc<AppState>,
        target_node_id: &str,
        task_id: &str,
        action_id: &str,
    ) -> ActionResult {
        if action_id.starts_with("admin") || action_id.starts_with("shell") {
            return ActionResult {
                ok: false,
                task_id: task_id.into(),
                action_id: action_id.into(),
                message: "Blocked: admin/shell actions are disabled via cloud relay".into(),
            };
        }

        let sess = match self.ensure_fresh_session(state).await {
            Ok(s) => s,
            Err(e) => {
                return ActionResult {
                    ok: false,
                    task_id: task_id.into(),
                    action_id: action_id.into(),
                    message: format!("Cloud session unavailable: {e}"),
                };
            }
        };

        let mut sent_rt = false;
        if let Ok(guard) = self.rt_outbound.read() {
            if let Some(tx) = guard.as_ref() {
                let payload = json!({
                    "event": "invoke_action",
                    "payload": {
                        "target_node_id": target_node_id,
                        "task_id": task_id,
                        "action_id": action_id,
                    }
                });
                sent_rt = tx.send(payload).is_ok();
            }
        }

        // Durable fallback in Control Plane (`lian_action_requests`)
        let durable_ok = self
            .http
            .post(format!("{}/rest/v1/lian_action_requests", sess.supabase_url))
            .header("apikey", &sess.anon_key)
            .bearer_auth(&sess.access_token)
            .header("Prefer", "return=minimal")
            .json(&json!({
                "user_id": sess.user_id,
                "target_node_id": target_node_id,
                "task_id": task_id,
                "action_id": action_id,
            }))
            .send()
            .await
            .map(|r| r.status().is_success())
            .unwrap_or(false);

        if sent_rt || durable_ok {
            ActionResult {
                ok: true,
                task_id: task_id.into(),
                action_id: action_id.into(),
                message: if sent_rt {
                    format!("Dispatched `{action_id}` via Supabase Realtime")
                } else {
                    format!("Queued `{action_id}` in Supabase Cloud action relay")
                },
            }
        } else {
            ActionResult {
                ok: false,
                task_id: task_id.into(),
                action_id: action_id.into(),
                message: "Failed to dispatch action via Supabase Cloud".into(),
            }
        }
    }

    pub fn start_if_authenticated(&self, state: &Arc<AppState>) {
        let has_session = self
            .session
            .read()
            .map(|s| s.is_some())
            .unwrap_or(false);
        if has_session {
            let st = Arc::clone(state);
            tokio::spawn(async move {
                st.cloud.spawn_workers(&st).await;
            });
        }
    }

    pub async fn login(&self, state: &Arc<AppState>, req: CloudAuthRequest) -> Result<CloudStatus> {
        self.authenticate(state, req, false).await
    }

    pub async fn signup(
        &self,
        state: &Arc<AppState>,
        req: CloudAuthRequest,
    ) -> Result<CloudStatus> {
        self.authenticate(state, req, true).await
    }

    /// Discover Supabase connection parameters from a Cloud Platform Web deployment
    /// (`GET <web_url>/api/lian-config.json` with fallback `/.well-known/lian-cloud.json`).
    pub async fn discover_cloud_web_config(&self, raw_url: &str) -> Result<LianWebConfig> {
        let base = raw_url.trim().trim_end_matches('/');
        if base.is_empty() {
            anyhow::bail!("Cloud Web URL is empty");
        }
        let is_https = base.starts_with("https://");
        let is_local_http = base.starts_with("http://localhost")
            || base.starts_with("http://127.0.0.1")
            || base.starts_with("http://[::1]");
        if !is_https && !is_local_http {
            anyhow::bail!(
                "Cloud Web URL must use https:// (http:// is only allowed for localhost/127.0.0.1)"
            );
        }

        let candidates = [
            format!("{base}/api/lian-config.json"),
            format!("{base}/.well-known/lian-cloud.json"),
        ];
        let mut last_err = String::new();
        for url in candidates {
            match self
                .http
                .get(&url)
                .timeout(Duration::from_secs(6))
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => {
                    let cfg: LianWebConfig = resp
                        .json()
                        .await
                        .with_context(|| format!("Invalid Lian config JSON from {url}"))?;
                    if cfg.mode != WebMode::Cloud {
                        anyhow::bail!(
                            "{url} reported mode `{:?}`, expected `cloud`",
                            cfg.mode
                        );
                    }
                    let sb_url = cfg.supabase_url.as_deref().unwrap_or("").trim();
                    let sb_key = cfg.supabase_anon_key.as_deref().unwrap_or("").trim();
                    if sb_url.is_empty() || sb_key.is_empty() {
                        anyhow::bail!(
                            "{url} is missing `supabase_url` or `supabase_anon_key`"
                        );
                    }
                    return Ok(cfg);
                }
                Ok(resp) => {
                    last_err = format!("{url} returned HTTP {}", resp.status());
                }
                Err(e) => {
                    last_err = format!("{url}: {e}");
                }
            }
        }
        anyhow::bail!("Failed to discover Lian Cloud config from {base}: {last_err}")
    }

    async fn authenticate(
        &self,
        state: &Arc<AppState>,
        req: CloudAuthRequest,
        is_signup: bool,
    ) -> Result<CloudStatus> {
        let mut resolved_url = req
            .supabase_url
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                std::env::var("LIAN_SUPABASE_URL")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
            });
        let mut resolved_key = req
            .anon_key
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                std::env::var("LIAN_SUPABASE_ANON_KEY")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
            });
        let cloud_web_url = req
            .web_url
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                std::env::var("LIAN_CLOUD_WEB_URL")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
            })
            .map(|s| s.trim().trim_end_matches('/').to_string());

        if let Some(ref web_url) = cloud_web_url {
            if resolved_url.is_none() || resolved_key.is_none() {
                let discovered = self.discover_cloud_web_config(web_url).await?;
                if resolved_url.is_none() {
                    resolved_url = discovered.supabase_url;
                }
                if resolved_key.is_none() {
                    resolved_key = discovered.supabase_anon_key;
                }
            }
        }

        let supabase_url = resolved_url
            .context(
                "Missing Supabase URL (pass `--web-url <CLOUD_WEB_URL>`, `--supabase-url`, or set LIAN_CLOUD_WEB_URL / LIAN_SUPABASE_URL)",
            )?
            .trim_end_matches('/')
            .to_string();

        let anon_key = resolved_key.context(
            "Missing Supabase publishable/anon key (pass `--web-url <CLOUD_WEB_URL>`, `--anon-key`, or set LIAN_SUPABASE_ANON_KEY)",
        )?;

        let endpoint = if is_signup {
            format!("{supabase_url}/auth/v1/signup")
        } else {
            format!("{supabase_url}/auth/v1/token?grant_type=password")
        };

        let resp = self
            .http
            .post(&endpoint)
            .header("apikey", &anon_key)
            .header("Content-Type", "application/json")
            .json(&json!({
                "email": req.email.trim(),
                "password": req.password,
            }))
            .send()
            .await
            .context("Failed to reach Supabase Auth")?;

        let status_code = resp.status();
        let body: Value = resp.json().await.unwrap_or_else(|_| json!({}));
        if !status_code.is_success() {
            let msg = body
                .get("error_description")
                .or_else(|| body.get("msg"))
                .or_else(|| body.get("message"))
                .and_then(|v| v.as_str())
                .unwrap_or("Authentication failed");
            self.set_error(state, Some(msg.to_string()));
            anyhow::bail!("Supabase Auth ({status_code}): {msg}");
        }

        let access_token = body
            .get("access_token")
            .and_then(|v| v.as_str())
            .map(String::from)
            .context(
                "Signup succeeded; please confirm your email in Supabase Auth before signing in",
            )?;
        let refresh_token = body
            .get("refresh_token")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let expires_in = body
            .get("expires_in")
            .and_then(|v| v.as_i64())
            .unwrap_or(3600);
        let user_id = body
            .pointer("/user/id")
            .and_then(|v| v.as_str())
            .context("Supabase Auth response missing user.id")?
            .to_string();
        let email = body
            .pointer("/user/email")
            .and_then(|v| v.as_str())
            .unwrap_or(req.email.trim())
            .to_string();

        let session = CloudSession {
            supabase_url: supabase_url.clone(),
            anon_key,
            cloud_web_url: cloud_web_url.clone(),
            access_token,
            refresh_token,
            expires_at: now_ms() + expires_in * 1000,
            user_id: user_id.clone(),
            email: email.clone(),
            include_raw: false,
        };

        self.persist_session(state, &session)?;
        if let Ok(mut guard) = self.session.write() {
            *guard = Some(session);
        }
        if let Ok(mut st) = self.status.write() {
            st.enabled = true;
            st.authenticated = true;
            st.supabase_url = supabase_url;
            st.cloud_web_url = cloud_web_url;
            st.user_id = Some(user_id);
            st.email = Some(email);
            st.last_error = None;
        }
        self.broadcast_status(state);
        self.spawn_workers(state).await;

        // Run an immediate Control Plane sync
        let _ = self.sync_once(state).await;
        Ok(self.status())
    }

    pub async fn logout(&self, state: &Arc<AppState>) -> CloudStatus {
        self.stop_workers().await;

        // Best-effort mark local node offline & revoke session on Supabase
        if let Some(sess) = self.current_session() {
            let url = format!(
                "{}/rest/v1/lian_nodes?user_id=eq.{}&node_id=eq.{}",
                sess.supabase_url, sess.user_id, state.node.node_id
            );
            let _ = self
                .http
                .patch(&url)
                .header("apikey", &sess.anon_key)
                .bearer_auth(&sess.access_token)
                .json(&json!({ "online": false }))
                .send()
                .await;

            let _ = self
                .http
                .post(format!("{}/auth/v1/logout", sess.supabase_url))
                .header("apikey", &sess.anon_key)
                .bearer_auth(&sess.access_token)
                .send()
                .await;
        }

        if let Ok(mut guard) = self.session.write() {
            *guard = None;
        }
        if let Ok(db) = state.db.lock() {
            let _ = db.delete_meta(META_CLOUD_SESSION);
        }

        // Remove cloud-sourced tasks (those tagged "cloud") and cloud-only remote nodes
        let cloud_task_ids: Vec<String> = state
            .tasks
            .iter()
            .filter(|e| e.value().tags.iter().any(|t| t == "cloud"))
            .map(|e| e.key().clone())
            .collect();
        for id in cloud_task_ids {
            state.remove_task(&id);
        }
        let cloud_node_ids: Vec<String> = state
            .remote_nodes
            .iter()
            .filter(|e| e.value().address.as_deref() == Some("supabase://cloud"))
            .map(|e| e.key().clone())
            .collect();
        for nid in cloud_node_ids {
            state.remote_nodes.remove(&nid);
        }
        state.broadcast_nodes();

        if let Ok(mut tx_guard) = self.rt_outbound.write() {
            *tx_guard = None;
        }

        let current_url = self.status().supabase_url;
        if let Ok(mut st) = self.status.write() {
            *st = CloudStatus {
                supabase_url: current_url,
                ..CloudStatus::default()
            };
        }
        self.broadcast_status(state);
        self.status()
    }

    pub async fn sync_once(&self, state: &Arc<AppState>) -> Result<CloudStatus> {
        let sess = self
            .ensure_fresh_session(state)
            .await
            .context("Not signed in to Lian Cloud")?;

        // 1. Register / heartbeat local node in Control Plane (`lian_nodes`)
        let node_row = json!([{
            "user_id": sess.user_id,
            "node_id": state.node.node_id,
            "hostname": state.node.hostname,
            "os": state.node.os,
            "arch": state.node.arch,
            "version": state.node.version,
            "public_key": state.public_key,
            "permission": "action",
            "online": true,
            "last_seen_at": iso_now(),
        }]);
        self.postgrest_upsert(&sess, "lian_nodes", "user_id,node_id", node_row)
            .await?;

        // 2. Two-way Board Sync (`lian_boards`):
        //    Pull remote board edits (e.g. view-level switches from Web/Mobile) first,
        //    then push local dirty or missing boards so remote edits are never clobbered.
        let last_sync_ms = self.status().last_sync_at.unwrap_or(0);
        let mut remote_board_ids = HashSet::new();
        let boards_url = format!("{}/rest/v1/lian_boards?select=*", sess.supabase_url);
        if let Ok(resp) = self
            .http
            .get(&boards_url)
            .header("apikey", &sess.anon_key)
            .bearer_auth(&sess.access_token)
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(rows) = resp.json::<Vec<Value>>().await {
                    for r in rows {
                        if let Some((board, remote_updated_ms)) = parse_cloud_board_row(&r) {
                            remote_board_ids.insert(board.id.clone());
                            let locally_dirty = self.dirty_boards.contains(&board.id);
                            if !locally_dirty && (last_sync_ms == 0 || remote_updated_ms > last_sync_ms) {
                                let should_apply = state
                                    .boards
                                    .get(&board.id)
                                    .map(|existing| {
                                        serde_json::to_string(existing.value()).ok()
                                            != serde_json::to_string(&board).ok()
                                    })
                                    .unwrap_or(true);
                                if should_apply {
                                    self.cloud_applied_boards.insert(board.id.clone());
                                    let _ = state.save_board(board);
                                }
                            }
                        }
                    }
                }
            }
        }

        let boards_rows: Vec<Value> = state
            .snapshot_boards()
            .into_iter()
            .filter(|b| {
                self.dirty_boards.contains(&b.id) || !remote_board_ids.contains(&b.id)
            })
            .map(|b| {
                json!({
                    "user_id": sess.user_id,
                    "board_id": b.id,
                    "name": b.name,
                    "description": b.description,
                    "layout": b.layout,
                    "widgets_json": b.widgets,
                })
            })
            .collect();
        if !boards_rows.is_empty() {
            self.postgrest_upsert(&sess, "lian_boards", "user_id,board_id", Value::Array(boards_rows))
                .await?;
        }
        self.dirty_boards.clear();

        // 3. Sync stripped local task summaries (`lian_task_snapshots` — `raw` strictly excluded!)
        let local_tasks = state.snapshot_local_tasks();
        let active_local_ids: HashSet<String> =
            local_tasks.iter().map(|t| t.id.clone()).collect();
        let task_rows: Vec<Value> = local_tasks
            .into_iter()
            .map(|t| {
                let s = CloudTaskSummary::from_task(&t);
                json!({
                    "user_id": sess.user_id,
                    "node_id": s.node_id,
                    "task_id": s.id,
                    "source_id": s.source_id,
                    "parent_id": s.parent_id,
                    "kind": s.kind,
                    "title": s.title,
                    "status": s.status,
                    "severity": s.severity,
                    "badge": s.badge,
                    "summary": s.summary,
                    "tags": s.tags,
                    "metrics_json": s.metrics,
                    "actions_json": s.actions,
                })
            })
            .collect();
        if !task_rows.is_empty() {
            self.postgrest_upsert(
                &sess,
                "lian_task_snapshots",
                "user_id,node_id,task_id",
                Value::Array(task_rows),
            )
            .await?;
        }
        // Reconcile stale snapshot rows for this local node
        self.prune_stale_local_snapshots(&sess, &state.node.node_id, &active_local_ids)
            .await;

        // 4. Pull other cloud-connected nodes & their snapshots
        let nodes_url = format!("{}/rest/v1/lian_nodes?select=*", sess.supabase_url);
        let mut cloud_node_count = 0usize;
        if let Ok(resp) = self
            .http
            .get(&nodes_url)
            .header("apikey", &sess.anon_key)
            .bearer_auth(&sess.access_token)
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(rows) = resp.json::<Vec<Value>>().await {
                    cloud_node_count = rows.len();
                    let mut seen_cloud_nodes = HashSet::new();
                    for r in rows {
                        let nid = r.get("node_id").and_then(|v| v.as_str()).unwrap_or("");
                        if nid.is_empty() || nid == state.node.node_id {
                            continue;
                        }
                        seen_cloud_nodes.insert(nid.to_string());
                        // Do not overwrite an active direct Ed25519 LAN peer with cloud metadata
                        if state.peer_senders.contains_key(nid) {
                            continue;
                        }
                        let raw_online = r.get("online").and_then(|v| v.as_bool()).unwrap_or(false);
                        let fresh = r
                            .get("last_seen_at")
                            .and_then(|v| v.as_str())
                            .and_then(parse_rfc3339_ms)
                            .map(|ts| now_ms().saturating_sub(ts) < 90_000)
                            .unwrap_or(raw_online);
                        let rn = NodeInfo {
                            node_id: nid.to_string(),
                            hostname: r
                                .get("hostname")
                                .and_then(|v| v.as_str())
                                .unwrap_or("cloud-node")
                                .to_string(),
                            os: r.get("os").and_then(|v| v.as_str()).unwrap_or("unknown").into(),
                            arch: r.get("arch").and_then(|v| v.as_str()).unwrap_or("unknown").into(),
                            version: r
                                .get("version")
                                .and_then(|v| v.as_str())
                                .unwrap_or("0.1.0")
                                .into(),
                            online: raw_online && fresh,
                            is_local: false,
                            public_key: r
                                .get("public_key")
                                .and_then(|v| v.as_str())
                                .map(String::from),
                            address: Some("supabase://cloud".into()),
                            permission: PeerPermission::Action,
                        };
                        state.remote_nodes.insert(nid.to_string(), rn);
                    }
                    // Prune deleted cloud nodes
                    let stale_nodes: Vec<String> = state
                        .remote_nodes
                        .iter()
                        .filter(|e| {
                            e.value().address.as_deref() == Some("supabase://cloud")
                                && !seen_cloud_nodes.contains(e.key())
                        })
                        .map(|e| e.key().clone())
                        .collect();
                    for nid in stale_nodes {
                        state.remote_nodes.remove(&nid);
                    }
                    state.broadcast_nodes();
                }
            }
        }

        // Pull remote cloud tasks (excluding local node & direct peers)
        let tasks_url = format!(
            "{}/rest/v1/lian_task_snapshots?select=*&node_id=neq.{}",
            sess.supabase_url, state.node.node_id
        );
        if let Ok(resp) = self
            .http
            .get(&tasks_url)
            .header("apikey", &sess.anon_key)
            .bearer_auth(&sess.access_token)
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(rows) = resp.json::<Vec<Value>>().await {
                    let mut seen_remote_task_ids = HashSet::new();
                    for r in rows {
                        let nid = r.get("node_id").and_then(|v| v.as_str()).unwrap_or("");
                        if nid.is_empty() || state.peer_senders.contains_key(nid) {
                            continue;
                        }
                        if let Some(task) = parse_cloud_task_row(&r) {
                            seen_remote_task_ids.insert(task.id.clone());
                            state.upsert_task(task);
                        }
                    }
                    // Prune stale cloud tasks that disappeared from Supabase
                    let stale_cloud_tasks: Vec<String> = state
                        .tasks
                        .iter()
                        .filter(|e| {
                            e.value().node_id != state.node.node_id
                                && e.value().tags.iter().any(|t| t == "cloud")
                                && !state.peer_senders.contains_key(&e.value().node_id)
                                && !seen_remote_task_ids.contains(e.key())
                        })
                        .map(|e| e.key().clone())
                        .collect();
                    for tid in stale_cloud_tasks {
                        state.remove_task(&tid);
                    }
                }
            }
        }

        // 5. Process any durable pending action requests targeting this node
        self.process_pending_actions(state, &sess).await;

        if let Ok(mut st) = self.status.write() {
            st.last_sync_at = Some(now_ms());
            st.last_error = None;
            st.cloud_node_count = cloud_node_count;
        }
        self.broadcast_status(state);
        Ok(self.status())
    }

    async fn process_pending_actions(&self, state: &Arc<AppState>, sess: &CloudSession) {
        let url = format!(
            "{}/rest/v1/lian_action_requests?target_node_id=eq.{}&status=eq.pending&order=created_at.asc&limit=10",
            sess.supabase_url, state.node.node_id
        );
        let resp = match self
            .http
            .get(&url)
            .header("apikey", &sess.anon_key)
            .bearer_auth(&sess.access_token)
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => r,
            _ => return,
        };

        let rows: Vec<Value> = match resp.json().await {
            Ok(v) => v,
            Err(_) => return,
        };

        for row in rows {
            let req_id = match row.get("id").and_then(|v| v.as_str()) {
                Some(id) => id,
                None => continue,
            };
            let task_id = row.get("task_id").and_then(|v| v.as_str()).unwrap_or("");
            let action_id = row.get("action_id").and_then(|v| v.as_str()).unwrap_or("");

            // Security guardrail: never allow arbitrary admin actions from cloud relay
            let res = if action_id.starts_with("admin") || action_id.starts_with("shell") {
                ActionResult {
                    ok: false,
                    task_id: task_id.into(),
                    action_id: action_id.into(),
                    message: "Blocked: admin/shell actions are disabled via cloud relay".into(),
                }
            } else {
                actions::invoke_action(state, task_id, action_id).await
            };

            let patch_url = format!(
                "{}/rest/v1/lian_action_requests?id=eq.{req_id}",
                sess.supabase_url
            );
            let _ = self
                .http
                .patch(&patch_url)
                .header("apikey", &sess.anon_key)
                .bearer_auth(&sess.access_token)
                .json(&json!({
                    "status": if res.ok { "completed" } else { "failed" },
                    "result_ok": res.ok,
                    "result_message": res.message,
                    "completed_at": iso_now(),
                }))
                .send()
                .await;
        }
    }

    async fn prune_stale_local_snapshots(
        &self,
        sess: &CloudSession,
        local_node_id: &str,
        active_ids: &HashSet<String>,
    ) {
        let existing_url = format!(
            "{}/rest/v1/lian_task_snapshots?select=task_id&node_id=eq.{}",
            sess.supabase_url, local_node_id
        );
        let resp = match self
            .http
            .get(&existing_url)
            .header("apikey", &sess.anon_key)
            .bearer_auth(&sess.access_token)
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => r,
            _ => return,
        };
        let rows: Vec<Value> = match resp.json().await {
            Ok(v) => v,
            Err(_) => return,
        };
        for row in rows {
            if let Some(tid) = row.get("task_id").and_then(|v| v.as_str()) {
                if !active_ids.contains(tid) {
                    let _ = self
                        .http
                        .delete(format!("{}/rest/v1/lian_task_snapshots", sess.supabase_url))
                        .header("apikey", &sess.anon_key)
                        .bearer_auth(&sess.access_token)
                        .query(&[
                            ("user_id", format!("eq.{}", sess.user_id)),
                            ("node_id", format!("eq.{local_node_id}")),
                            ("task_id", format!("eq.{tid}")),
                        ])
                        .send()
                        .await;
                }
            }
        }
    }

    async fn postgrest_upsert(
        &self,
        sess: &CloudSession,
        table: &str,
        on_conflict: &str,
        body: Value,
    ) -> Result<()> {
        let url = format!(
            "{}/rest/v1/{table}?on_conflict={on_conflict}",
            sess.supabase_url
        );
        let resp = self
            .http
            .post(&url)
            .header("apikey", &sess.anon_key)
            .bearer_auth(&sess.access_token)
            .header("Prefer", "resolution=merge-duplicates,return=minimal")
            .json(&body)
            .send()
            .await?;
        if !resp.status().is_success() {
            let code = resp.status();
            let txt = resp.text().await.unwrap_or_default();
            anyhow::bail!("PostgREST {table} upsert failed ({code}): {txt}");
        }
        Ok(())
    }

    async fn ensure_fresh_session(&self, state: &Arc<AppState>) -> Result<CloudSession> {
        let sess = self
            .current_session()
            .context("No active cloud session")?;

        // Refresh if within 2 minutes of expiry
        if !sess.refresh_token.is_empty() && now_ms() + 120_000 >= sess.expires_at {
            let url = format!("{}/auth/v1/token?grant_type=refresh_token", sess.supabase_url);
            if let Ok(resp) = self
                .http
                .post(&url)
                .header("apikey", &sess.anon_key)
                .json(&json!({ "refresh_token": sess.refresh_token }))
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(body) = resp.json::<Value>().await {
                        if let Some(new_at) = body.get("access_token").and_then(|v| v.as_str()) {
                            let new_rt = body
                                .get("refresh_token")
                                .and_then(|v| v.as_str())
                                .unwrap_or(&sess.refresh_token)
                                .to_string();
                            let exp_in = body
                                .get("expires_in")
                                .and_then(|v| v.as_i64())
                                .unwrap_or(3600);
                            let refreshed = CloudSession {
                                access_token: new_at.to_string(),
                                refresh_token: new_rt,
                                expires_at: now_ms() + exp_in * 1000,
                                ..sess
                            };
                            let _ = self.persist_session(state, &refreshed);
                            if let Ok(mut guard) = self.session.write() {
                                *guard = Some(refreshed.clone());
                            }
                            return Ok(refreshed);
                        }
                    }
                }
            }
        }
        Ok(sess)
    }

    async fn spawn_workers(&self, state: &Arc<AppState>) {
        self.stop_workers().await;

        let mut list = self.handles.lock().await;

        // Worker 1: Periodic Control Plane Sync (15s)
        let st_sync = Arc::clone(state);
        let h_sync = tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(15)).await;
                if st_sync.cloud.current_session().is_none() {
                    break;
                }
                if let Err(e) = st_sync.cloud.sync_once(&st_sync).await {
                    debug!("Cloud periodic sync warning: {}", e);
                    st_sync.cloud.set_error(&st_sync, Some(e.to_string()));
                }
            }
        });
        list.push(h_sync.abort_handle());

        // Worker 2: Supabase Realtime Broadcast Live Data Plane
        let st_rt = Arc::clone(state);
        let h_rt = tokio::spawn(async move {
            let mut backoff = 2u64;
            loop {
                let sess = match st_rt.cloud.ensure_fresh_session(&st_rt).await {
                    Ok(s) => s,
                    Err(_) => break,
                };
                match run_realtime_session(&st_rt, &sess).await {
                    Ok(()) => backoff = 2,
                    Err(e) => {
                        debug!("Supabase Realtime disconnected: {}", e);
                        st_rt.cloud.set_realtime_connected(&st_rt, false);
                    }
                }
                if st_rt.cloud.current_session().is_none() {
                    break;
                }
                tokio::time::sleep(Duration::from_secs(backoff)).await;
                backoff = (backoff * 2).min(30);
            }
        });
        list.push(h_rt.abort_handle());
    }

    async fn stop_workers(&self) {
        let mut list = self.handles.lock().await;
        for h in list.drain(..) {
            h.abort();
        }
    }

    fn current_session(&self) -> Option<CloudSession> {
        self.session.read().ok().and_then(|s| s.clone())
    }

    fn persist_session(&self, state: &AppState, session: &CloudSession) -> Result<()> {
        let json = serde_json::to_string(session)?;
        if let Ok(db) = state.db.lock() {
            db.set_meta(META_CLOUD_SESSION, &json)?;
        }
        Ok(())
    }

    fn set_realtime_connected(&self, state: &AppState, val: bool) {
        if let Ok(mut st) = self.status.write() {
            st.realtime_connected = val;
        }
        self.broadcast_status(state);
    }

    fn set_error(&self, state: &AppState, err: Option<String>) {
        if let Ok(mut st) = self.status.write() {
            st.last_error = err;
        }
        self.broadcast_status(state);
    }

    fn broadcast_status(&self, state: &AppState) {
        let _ = state.tx.send(WsServerFrame::CloudUpdated {
            cloud: self.status(),
        });
    }
}

/// Live Data Plane: Phoenix WebSocket to Supabase Realtime Broadcast channel `realtime:lian:user:<uid>`.
async fn run_realtime_session(state: &Arc<AppState>, sess: &CloudSession) -> Result<()> {
    let ws_base = sess
        .supabase_url
        .replacen("https://", "wss://", 1)
        .replacen("http://", "ws://", 1);
    let ws_url = format!(
        "{ws_base}/realtime/v1/websocket?apikey={}&vsn=1.0.0",
        sess.anon_key
    );

    let (ws_stream, _) = tokio_tungstenite::connect_async(&ws_url).await?;
    let (mut sink, mut stream) = ws_stream.split();

    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Value>();
    if let Ok(mut guard) = state.cloud.rt_outbound.write() {
        *guard = Some(out_tx);
    }

    let topic = format!("realtime:lian:user:{}", sess.user_id);
    let join = json!({
        "topic": topic,
        "event": "phx_join",
        "payload": {
            "config": {
                "broadcast": { "ack": false, "self": false },
                "presence": { "key": state.node.node_id },
            },
            "access_token": sess.access_token,
        },
        "ref": "1",
    });
    sink.send(TungMsg::Text(join.to_string().into())).await?;

    let mut rx = state.tx.subscribe();
    let mut heartbeat = tokio::time::interval(Duration::from_secs(25));
    let mut seq = 2u64;
    let local_node_id = state.node.node_id.clone();
    let mut current_access_token = sess.access_token.clone();
    let mut local_task_ids: HashSet<String> = state
        .snapshot_local_tasks()
        .into_iter()
        .map(|t| t.id)
        .collect();

    loop {
        tokio::select! {
            _ = heartbeat.tick() => {
                seq += 1;
                let hb = json!({
                    "topic": "phoenix",
                    "event": "heartbeat",
                    "payload": {},
                    "ref": seq.to_string(),
                });
                sink.send(TungMsg::Text(hb.to_string().into())).await?;

                // Keep long-lived Realtime channel authorized after JWT refresh
                if let Ok(fresh) = state.cloud.ensure_fresh_session(state).await {
                    if fresh.access_token != current_access_token {
                        current_access_token = fresh.access_token;
                        seq += 1;
                        let refresh_msg = json!({
                            "topic": topic,
                            "event": "access_token",
                            "payload": { "access_token": current_access_token },
                            "ref": seq.to_string(),
                        });
                        sink.send(TungMsg::Text(refresh_msg.to_string().into())).await?;
                    }
                }
            }
            Some(outbound) = out_rx.recv() => {
                let inner_event = outbound
                    .get("event")
                    .and_then(|v| v.as_str())
                    .unwrap_or("invoke_action");
                let inner_payload = outbound
                    .get("payload")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                seq += 1;
                let msg = json!({
                    "topic": topic,
                    "event": "broadcast",
                    "payload": {
                        "type": "broadcast",
                        "event": inner_event,
                        "payload": inner_payload,
                    },
                    "ref": seq.to_string(),
                });
                sink.send(TungMsg::Text(msg.to_string().into())).await?;
            }
            Ok(frame) = rx.recv() => {
                match frame {
                    WsServerFrame::TaskUpsert { task } if task.node_id == local_node_id => {
                        local_task_ids.insert(task.id.clone());
                        let summary = CloudTaskSummary::from_task(&task);
                        seq += 1;
                        let msg = json!({
                            "topic": topic,
                            "event": "broadcast",
                            "payload": {
                                "type": "broadcast",
                                "event": "task_upsert",
                                "payload": summary,
                            },
                            "ref": seq.to_string(),
                        });
                        sink.send(TungMsg::Text(msg.to_string().into())).await?;
                    }
                    WsServerFrame::TaskRemove { id } if local_task_ids.remove(&id) => {
                        seq += 1;
                        let msg = json!({
                            "topic": topic,
                            "event": "broadcast",
                            "payload": {
                                "type": "broadcast",
                                "event": "task_remove",
                                "payload": { "id": id, "node_id": local_node_id },
                            },
                            "ref": seq.to_string(),
                        });
                        sink.send(TungMsg::Text(msg.to_string().into())).await?;
                    }
                    WsServerFrame::BoardUpdated { board } => {
                        // Avoid echoing back a board update we just applied from Supabase
                        if state.cloud.cloud_applied_boards.remove(&board.id).is_none() {
                            state.cloud.dirty_boards.insert(board.id.clone());
                            seq += 1;
                            let msg = json!({
                                "topic": topic,
                                "event": "broadcast",
                                "payload": {
                                    "type": "broadcast",
                                    "event": "board_updated",
                                    "payload": board,
                                },
                                "ref": seq.to_string(),
                            });
                            sink.send(TungMsg::Text(msg.to_string().into())).await?;
                        }
                    }
                    _ => {}
                }
            }
            maybe_msg = stream.next() => {
                match maybe_msg {
                    Some(Ok(TungMsg::Text(txt))) => {
                        if let Ok(v) = serde_json::from_str::<Value>(&txt) {
                            let ev_name = v.get("event").and_then(|e| e.as_str());
                            if ev_name == Some("phx_reply") && v.get("ref").and_then(|r| r.as_str()) == Some("1") {
                                let status = v.pointer("/payload/status").and_then(|s| s.as_str());
                                if status == Some("ok") {
                                    state.cloud.set_realtime_connected(state, true);
                                    info!("Connected to Supabase Realtime Broadcast ({topic})");
                                } else {
                                    let reason = v.pointer("/payload/response/reason")
                                        .and_then(|r| r.as_str())
                                        .unwrap_or("join rejected");
                                    warn!("Supabase Realtime join failed: {}", reason);
                                    state.cloud.set_error(state, Some(format!("Realtime join failed: {reason}")));
                                    break;
                                }
                            } else if ev_name == Some("broadcast") {
                                if let Some(inner_ev) = v.pointer("/payload/event").and_then(|e| e.as_str()) {
                                    let inner_payload = v.pointer("/payload/payload").cloned().unwrap_or_else(|| json!({}));
                                    match inner_ev {
                                        "task_upsert" => {
                                            if let Ok(summary) = serde_json::from_value::<CloudTaskSummary>(inner_payload) {
                                                if summary.node_id != local_node_id && !state.peer_senders.contains_key(&summary.node_id) {
                                                    let mut t = summary.into_task_item();
                                                    if !t.tags.iter().any(|x| x == "cloud") {
                                                        t.tags.push("cloud".into());
                                                    }
                                                    state.upsert_task(t);
                                                }
                                            }
                                        }
                                        "task_remove" => {
                                            if let Some(id) = inner_payload.get("id").and_then(|x| x.as_str()) {
                                                let nid = inner_payload.get("node_id").and_then(|x| x.as_str()).unwrap_or("");
                                                if nid != local_node_id {
                                                    state.remove_task(id);
                                                }
                                            }
                                        }
                                        "board_updated" => {
                                            if let Ok(board) = serde_json::from_value::<BoardConfig>(inner_payload) {
                                                state.cloud.cloud_applied_boards.insert(board.id.clone());
                                                let _ = state.save_board(board);
                                            }
                                        }
                                        "action_result" => {
                                            if let Ok(res) = serde_json::from_value::<ActionResult>(inner_payload) {
                                                let _ = state.tx.send(WsServerFrame::ActionResult { result: res });
                                            }
                                        }
                                        "invoke_action" => {
                                            let target = inner_payload.get("target_node_id").and_then(|x| x.as_str()).unwrap_or("");
                                            if target == local_node_id {
                                                let task_id = inner_payload.get("task_id").and_then(|x| x.as_str()).unwrap_or("");
                                                let action_id = inner_payload.get("action_id").and_then(|x| x.as_str()).unwrap_or("");
                                                let res = if action_id.starts_with("admin") || action_id.starts_with("shell") {
                                                    ActionResult {
                                                        ok: false,
                                                        task_id: task_id.into(),
                                                        action_id: action_id.into(),
                                                        message: "Blocked: admin actions are disabled via cloud".into(),
                                                    }
                                                } else {
                                                    actions::invoke_action(state, task_id, action_id).await
                                                };
                                                seq += 1;
                                                let reply = json!({
                                                    "topic": topic,
                                                    "event": "broadcast",
                                                    "payload": {
                                                        "type": "broadcast",
                                                        "event": "action_result",
                                                        "payload": res,
                                                    },
                                                    "ref": seq.to_string(),
                                                });
                                                let _ = sink.send(TungMsg::Text(reply.to_string().into())).await;
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        }
                    }
                    Some(Ok(TungMsg::Close(_))) | None => break,
                    Some(Err(e)) => {
                        warn!("Realtime stream error: {}", e);
                        break;
                    }
                    _ => {}
                }
            }
        }
    }

    if let Ok(mut guard) = state.cloud.rt_outbound.write() {
        *guard = None;
    }
    state.cloud.set_realtime_connected(state, false);
    Ok(())
}

fn parse_cloud_task_row(r: &Value) -> Option<TaskItem> {
    let id = r.get("task_id")?.as_str()?.to_string();
    let node_id = r.get("node_id")?.as_str()?.to_string();
    let source_id = r
        .get("source_id")
        .and_then(|v| v.as_str())
        .unwrap_or("cloud")
        .to_string();
    let title = r
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or(&id)
        .to_string();
    let status = r
        .get("status")
        .and_then(|v| v.as_str())
        .map(TaskStatus::parse)
        .unwrap_or(TaskStatus::Unknown);
    let severity = match r.get("severity").and_then(|v| v.as_str()) {
        Some("attention") => TaskSeverity::Attention,
        Some("warning") => TaskSeverity::Warning,
        Some("critical") => TaskSeverity::Critical,
        _ => status.default_severity(),
    };
    let mut tags: Vec<String> = r
        .get("tags")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    if !tags.iter().any(|x| x == "cloud") {
        tags.push("cloud".into());
    }
    let metrics = r
        .get("metrics_json")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let actions = r
        .get("actions_json")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();

    Some(TaskItem {
        id,
        node_id,
        source_id,
        parent_id: r.get("parent_id").and_then(|v| v.as_str()).map(String::from),
        kind: r
            .get("kind")
            .and_then(|v| v.as_str())
            .unwrap_or("custom")
            .to_string(),
        title,
        status,
        severity,
        progress: None,
        tags,
        badge: r
            .get("badge")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        summary: r
            .get("summary")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        metrics,
        payload: json!({ "via": "supabase_cloud" }),
        raw: None,
        actions,
        started_at: None,
        updated_at: r
            .get("updated_at")
            .and_then(|v| v.as_str())
            .and_then(parse_rfc3339_ms)
            .unwrap_or_else(now_ms),
        ttl_ms: None,
    })
}

fn parse_cloud_board_row(r: &Value) -> Option<(BoardConfig, i64)> {
    let id = r.get("board_id")?.as_str()?.to_string();
    let name = r
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or(&id)
        .to_string();
    let description = r
        .get("description")
        .and_then(|v| v.as_str())
        .map(String::from);
    let layout = match r.get("layout").and_then(|v| v.as_str()) {
        Some("grid") => BoardLayout::Grid,
        Some("list") => BoardLayout::List,
        Some("hud") => BoardLayout::Hud,
        _ => BoardLayout::Columns,
    };
    let widgets = r
        .get("widgets_json")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let updated_ms = r
        .get("updated_at")
        .and_then(|v| v.as_str())
        .and_then(parse_rfc3339_ms)
        .unwrap_or(0);
    Some((
        BoardConfig {
            id,
            name,
            description,
            layout,
            widgets,
        },
        updated_ms,
    ))
}

fn iso_now() -> String {
    // Simple RFC3339-compatible UTC timestamp using UNIX seconds (Postgres accepts `to_timestamp` or ISO)
    // PostgREST accepts Unix epoch? No, ISO-8601. Let's format accurately without extra chrono dep!
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    format_unix_rfc3339(secs)
}

fn format_unix_rfc3339(secs: i64) -> String {
    // Howard Hinnant civil-from-days algorithm
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Minimal RFC3339 UTC parser (`YYYY-MM-DDTHH:MM:SS...`) returning Unix ms.
fn parse_rfc3339_ms(s: &str) -> Option<i64> {
    if s.len() < 19 {
        return None;
    }
    let y: i64 = s.get(0..4)?.parse().ok()?;
    let m: i64 = s.get(5..7)?.parse().ok()?;
    let d: i64 = s.get(8..10)?.parse().ok()?;
    let hh: i64 = s.get(11..13)?.parse().ok()?;
    let mm: i64 = s.get(14..16)?.parse().ok()?;
    let ss: i64 = s.get(17..19)?.parse().ok()?;

    // Howard Hinnant days-from-civil
    let y_adj = if m <= 2 { y - 1 } else { y };
    let era = if y_adj >= 0 { y_adj } else { y_adj - 399 } / 400;
    let yoe = (y_adj - era * 400) as u64;
    let mp = (if m > 2 { m - 3 } else { m + 9 }) as u64;
    let doy = (153 * mp + 2) / 5 + (d as u64) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + (doe as i64) - 719_468;
    Some((days * 86_400 + hh * 3600 + mm * 60 + ss) * 1000)
}
