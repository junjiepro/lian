use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::{Context, Result};
use dashmap::{DashMap, DashSet};
use futures_util::{SinkExt, StreamExt};
use lian_core::{
    now_ms, ActionResult, BoardConfig, BoardLayout, CloudAuthRequest, CloudSession, CloudStatus,
    CloudTaskSummary, LianWebConfig, NodeInfo, PeerPermission, TaskItem, TaskSeverity, TaskStatus,
    WebMode, WsServerFrame,
};
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc, Mutex, Notify};
use tokio_tungstenite::tungstenite::Message as TungMsg;
use tracing::{debug, info, warn};

use crate::actions;
use crate::db::Db;
use crate::http_client::{secure_http_url, HttpClient, RequestBuilder};
use crate::secrets::SecretStore;
use crate::state::AppState;

const META_CLOUD_SESSION_LEGACY: &str = "cloud_session";
const META_CLOUD_SESSION_META: &str = "cloud_session_meta";
const SECRET_CLOUD_SESSION: &str = "cloud_session";
const BULK_DELETE_CHUNK_SIZE: usize = 100;
const ACTION_SEEN_LIMIT: usize = 4096;

#[derive(Default)]
struct ActionSeen {
    // None means claimed/in flight; never evict these and allow a concurrent replay.
    results: HashMap<String, Option<ActionResult>>,
    completed: VecDeque<String>,
}

enum ActionClaim {
    New,
    Pending,
    Completed(ActionResult),
}

impl ActionSeen {
    fn claim(&mut self, id: &str) -> ActionClaim {
        if let Some(result) = self.results.get(id) {
            return match result {
                Some(result) => ActionClaim::Completed(result.clone()),
                None => ActionClaim::Pending,
            };
        }
        while self.results.len() >= ACTION_SEEN_LIMIT {
            let Some(oldest) = self.completed.pop_front() else {
                return ActionClaim::Pending; // Backpressure rather than lose in-flight dedup.
            };
            self.results.remove(&oldest);
        }
        self.results.insert(id.into(), None);
        ActionClaim::New
    }

    fn complete(&mut self, id: String, result: ActionResult) {
        self.results.insert(id.clone(), Some(result));
        self.completed.push_back(id);
    }
}

#[derive(Debug, PartialEq, Eq)]
enum OutcomeRelayAction<'a> {
    ResolveDecision {
        decision_id: &'a str,
        option_id: &'a str,
    },
    ArchiveArtifact {
        artifact_id: &'a str,
        archived: bool,
    },
}

fn parse_outcome_relay_action(action_id: &str) -> Result<Option<OutcomeRelayAction<'_>>> {
    if let Some(rest) = action_id.strip_prefix("decision_resolve:") {
        // Decision IDs can contain colons (e.g. guardrail:claude-code:<session>).
        let (decision_id, option_id) = rest
            .rsplit_once(':')
            .filter(|(id, option)| !id.trim().is_empty() && !option.trim().is_empty())
            .context("Expected decision_resolve:<decision_id>:<option_id>")?;
        return Ok(Some(OutcomeRelayAction::ResolveDecision {
            decision_id,
            option_id,
        }));
    }
    for (prefix, archived) in [("artifact_archive:", true), ("artifact_restore:", false)] {
        if let Some(artifact_id) = action_id.strip_prefix(prefix) {
            if artifact_id.trim().is_empty() {
                anyhow::bail!("Expected {prefix}<artifact_id>");
            }
            return Ok(Some(OutcomeRelayAction::ArchiveArtifact {
                artifact_id,
                archived,
            }));
        }
    }
    Ok(None)
}

pub struct CloudBridge {
    session: RwLock<Option<CloudSession>>,
    status: RwLock<CloudStatus>,
    rt_outbound: RwLock<Option<mpsc::UnboundedSender<Value>>>,
    dirty_boards: DashMap<String, u64>,
    boards_dirty_gen: AtomicU64,
    boards_synced_gen: AtomicU64,
    cloud_applied_boards: DashSet<String>,
    dirty_tasks: DashSet<String>,
    deleted_tasks: DashSet<String>,
    last_synced_hashes: DashMap<String, u64>,
    full_task_resync: AtomicBool,
    sync_requested: Notify,
    sync_lock: Mutex<()>,
    handles: Mutex<Vec<tokio::task::AbortHandle>>,
    seen_actions: Mutex<ActionSeen>,
    http: HttpClient,
}

impl CloudBridge {
    pub fn load(db: &Db, secrets: &SecretStore) -> Self {
        let env_url = std::env::var("LIAN_SUPABASE_URL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_default();

        // Primary: load session (including access_token & refresh_token) from SecretStore.
        let mut saved_session: Option<CloudSession> = secrets
            .get(SECRET_CLOUD_SESSION)
            .and_then(|raw| serde_json::from_str(&raw).ok());

        // Seamless migration from legacy plaintext SQLite `meta.cloud_session` -> SecretStore.
        if saved_session.is_none() {
            if let Ok(Some(raw)) = db.get_meta(META_CLOUD_SESSION_LEGACY) {
                if let Ok(migrated) = serde_json::from_str::<CloudSession>(&raw) {
                    match secrets.try_set(SECRET_CLOUD_SESSION, &raw) {
                        Ok(()) => {
                            if let Err(error) = save_session_non_secret_meta(db, &migrated)
                                .and_then(|_| db.delete_meta(META_CLOUD_SESSION_LEGACY))
                            {
                                warn!("Cloud session persisted, but legacy metadata cleanup failed: {error}");
                            } else {
                                info!("Migrated cloud session tokens from SQLite to SecretStore");
                            }
                        }
                        Err(error) => warn!(
                            "Cloud session migration failed; retaining legacy tokens: {error}"
                        ),
                    }
                    saved_session = Some(migrated);
                }
            }
        } else if let Some(session) = &saved_session {
            // Reading a legacy Windows plaintext file is not proof that DPAPI
            // migration succeeded. Confirm a fresh write before deleting SQLite.
            let persisted = serde_json::to_string(session)
                .map_err(std::io::Error::other)
                .and_then(|raw| secrets.try_set(SECRET_CLOUD_SESSION, &raw));
            match persisted {
                Ok(()) => {
                    if let Err(error) = db.delete_meta(META_CLOUD_SESSION_LEGACY) {
                        warn!("Failed to clean persisted legacy cloud session: {error}");
                    }
                }
                Err(error) => {
                    warn!("Failed to persist cloud session; retaining legacy tokens: {error}")
                }
            }
        }

        let mut status = match &saved_session {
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

        if let Some(session) = &saved_session {
            if let Err(error) = validate_supabase_url(&session.supabase_url) {
                status.enabled = false;
                status.authenticated = false;
                status.last_error = Some(error.to_string());
                // Retain invalid legacy credentials on disk, but never send them.
                saved_session = None;
            }
        }

        let http = HttpClient::new(Duration::from_secs(10)).follow_safe_redirects(true);

        Self {
            session: RwLock::new(saved_session),
            status: RwLock::new(status),
            rt_outbound: RwLock::new(None),
            dirty_boards: DashMap::new(),
            boards_dirty_gen: AtomicU64::new(0),
            boards_synced_gen: AtomicU64::new(0),
            cloud_applied_boards: DashSet::new(),
            dirty_tasks: DashSet::new(),
            deleted_tasks: DashSet::new(),
            last_synced_hashes: DashMap::new(),
            full_task_resync: AtomicBool::new(true),
            sync_requested: Notify::new(),
            sync_lock: Mutex::new(()),
            handles: Mutex::new(Vec::new()),
            seen_actions: Mutex::new(ActionSeen::default()),
            http,
        }
    }

    pub fn mark_full_resync(&self) {
        self.full_task_resync.store(true, Ordering::Release);
    }

    pub fn mark_board_dirty(&self, board_id: &str) {
        if self.cloud_applied_boards.contains(board_id) {
            return;
        }
        // Publish the board entry under its shard lock before publishing its generation.
        let mut pending = self.dirty_boards.entry(board_id.to_string()).or_insert(0);
        let generation = self.boards_dirty_gen.fetch_add(1, Ordering::AcqRel) + 1;
        *pending = generation;
    }

    pub fn status(&self) -> CloudStatus {
        self.status.read().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn is_authenticated(&self) -> bool {
        self.session.read().map(|s| s.is_some()).unwrap_or(false)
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

        if state
            .remote_nodes
            .get(target_node_id)
            .is_some_and(|node| !node.permission.allows(PeerPermission::Action))
        {
            return ActionResult {
                ok: false,
                task_id: task_id.into(),
                action_id: action_id.into(),
                message: "Blocked: target node does not permit cloud actions".into(),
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

        // action_id is the operation (e.g. refresh), not a unique invocation.
        // Reuse one request UUID as the Broadcast action identity and queue PK.
        let request_id = uuid::Uuid::new_v4().to_string();
        let mut sent_rt = false;
        if let Ok(guard) = self.rt_outbound.read() {
            if let Some(tx) = guard.as_ref() {
                let payload = json!({
                    "event": "invoke_action",
                    "payload": {
                        "request_id": request_id,
                        "target_node_id": target_node_id,
                        "task_id": task_id,
                        "action_id": action_id,
                    }
                });
                sent_rt = tx.send(payload).is_ok();
            }
        }

        // Durable fallback in Control Plane (`lian_action_requests`)
        let durable_ok = with_json_body(
            self.http
                .post(format!(
                    "{}/rest/v1/lian_action_requests",
                    sess.supabase_url
                ))
                .header("apikey", &sess.anon_key)
                .bearer_auth(&sess.access_token)
                .header("Prefer", "return=minimal"),
            &json!({
                "id": request_id,
                "user_id": sess.user_id,
                "target_node_id": target_node_id,
                "task_id": task_id,
                "action_id": action_id,
            }),
        )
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

    /// Atomically claim before either transport executes. Completed duplicates
    /// return the cached outcome so a late durable row can still be acknowledged.
    async fn handle_remote_action_once(
        &self,
        state: &Arc<AppState>,
        user_id: &str,
        request_id: &str,
        task_id: &str,
        action_id: &str,
    ) -> Option<ActionResult> {
        let request_id = uuid::Uuid::parse_str(request_id).ok()?;
        let id = format!("{user_id}:{request_id}");
        let claim = self.seen_actions.lock().await.claim(&id);
        match claim {
            ActionClaim::Completed(result) => return Some(result),
            ActionClaim::Pending => return None,
            ActionClaim::New => {}
        }
        let result = self.handle_remote_action(state, task_id, action_id).await;
        self.seen_actions.lock().await.complete(id, result.clone());
        Some(result)
    }

    /// Shared execution path for node-scoped Realtime and durable cloud actions.
    async fn handle_remote_action(
        &self,
        state: &Arc<AppState>,
        task_id: &str,
        action_id: &str,
    ) -> ActionResult {
        let failure = |message: String| ActionResult {
            ok: false,
            task_id: task_id.into(),
            action_id: action_id.into(),
            message,
        };
        if action_id.starts_with("admin") || action_id.starts_with("shell") {
            return failure("Blocked: admin/shell actions are disabled via cloud relay".into());
        }
        if !state.node.permission.allows(PeerPermission::Action) {
            return failure("Blocked: this node does not permit cloud actions".into());
        }
        let action = match parse_outcome_relay_action(action_id) {
            Ok(action) => action,
            Err(error) => return failure(error.to_string()),
        };
        let result = match action {
            Some(OutcomeRelayAction::ResolveDecision {
                decision_id,
                option_id,
            }) => resolve_cloud_decision(state, decision_id, option_id, action_id).await,
            Some(OutcomeRelayAction::ArchiveArtifact {
                artifact_id,
                archived,
            }) => {
                let owner = state
                    .tasks
                    .iter()
                    .find(|task| {
                        task.node_id == state.node.node_id
                            && task
                                .artifacts
                                .iter()
                                .any(|artifact| artifact.id == artifact_id)
                    })
                    .map(|task| task.id.clone());
                let updated = owner.as_ref().and_then(|id| {
                    state.mutate_task(id, |current| {
                        let mut task = current?;
                        if task.node_id != state.node.node_id {
                            return None;
                        }
                        task.artifacts
                            .iter_mut()
                            .find(|a| a.id == artifact_id)?
                            .archived = archived;
                        task.updated_at = now_ms();
                        Some(task)
                    })
                });
                ActionResult {
                    ok: updated.is_some(),
                    task_id: owner.unwrap_or_else(|| task_id.into()),
                    action_id: action_id.into(),
                    message: if updated.is_some() {
                        format!(
                            "Artifact `{artifact_id}` {}",
                            if archived { "archived" } else { "restored" }
                        )
                    } else {
                        "Artifact not found on this node".into()
                    },
                }
            }
            None => {
                // A relay targeted at this node must never forward actions to another node.
                if !state
                    .tasks
                    .get(task_id)
                    .is_some_and(|task| task.node_id == state.node.node_id)
                {
                    return failure("Task not found on this node".into());
                }
                return actions::invoke_action(state, task_id, action_id).await;
            }
        };
        if result.ok {
            // Also schedule durable sync when Realtime is disconnected or its receiver lags.
            self.dirty_tasks.insert(result.task_id.clone());
            self.sync_requested.notify_one();
        }
        state.broadcast(WsServerFrame::ActionResult {
            result: result.clone(),
        });
        result
    }

    pub fn start_if_authenticated(&self, state: &Arc<AppState>) {
        let has_session = self.session.read().map(|s| s.is_some()).unwrap_or(false);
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
        let is_local_http = is_http_loopback_base(base);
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
                    let cfg: LianWebConfig = resp.json()
                        .with_context(|| format!("Invalid Lian config JSON from {url}"))?;
                    if cfg.mode != WebMode::Cloud {
                        anyhow::bail!("{url} reported mode `{:?}`, expected `cloud`", cfg.mode);
                    }
                    let sb_url = cfg.supabase_url.as_deref().unwrap_or("").trim();
                    let sb_key = cfg.supabase_anon_key.as_deref().unwrap_or("").trim();
                    if sb_url.is_empty() || sb_key.is_empty() {
                        anyhow::bail!("{url} is missing `supabase_url` or `supabase_anon_key`");
                    }
                    validate_supabase_url(sb_url)?;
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
        let mut resolved_key = req.anon_key.filter(|s| !s.trim().is_empty()).or_else(|| {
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
            .trim()
            .trim_end_matches('/')
            .to_string();
        validate_supabase_url(&supabase_url)?;

        let anon_key = resolved_key.context(
            "Missing Supabase publishable/anon key (pass `--web-url <CLOUD_WEB_URL>`, `--anon-key`, or set LIAN_SUPABASE_ANON_KEY)",
        )?;

        let endpoint = if is_signup {
            format!("{supabase_url}/auth/v1/signup")
        } else {
            format!("{supabase_url}/auth/v1/token?grant_type=password")
        };

        let resp = with_json_body(
            self.http.post(&endpoint).header("apikey", &anon_key),
            &json!({
                "email": req.email.trim(),
                "password": req.password,
            }),
        )
        .send()
        .await
        .context("Failed to reach Supabase Auth")?;

        let status_code = resp.status();
        let body: Value = resp.json().unwrap_or_else(|_| json!({}));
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

        self.persist_session(state, &session).await?;
        if let Ok(mut guard) = self.session.write() {
            *guard = Some(session);
        }
        self.dirty_tasks.clear();
        self.deleted_tasks.clear();
        self.last_synced_hashes.clear();
        self.full_task_resync.store(true, Ordering::Relaxed);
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
            let _ = with_json_body(
                self.http
                    .patch(&url)
                    .header("apikey", &sess.anon_key)
                    .bearer_auth(&sess.access_token),
                &json!({ "online": false }),
            )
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
        let st = Arc::clone(state);
        let _ = tokio::task::spawn_blocking(move || {
            st.secrets.delete(SECRET_CLOUD_SESSION);
        })
        .await;
        if let Ok(db) = state.db.lock() {
            let _ = db.delete_meta(META_CLOUD_SESSION_LEGACY);
            let _ = db.delete_meta(META_CLOUD_SESSION_META);
        }
        self.dirty_tasks.clear();
        self.deleted_tasks.clear();
        self.last_synced_hashes.clear();
        self.full_task_resync.store(true, Ordering::Relaxed);

        // Remove cloud-sourced tasks (those tagged "cloud") and cloud-only remote nodes
        let cloud_task_ids: Vec<(String, String)> = state
            .tasks
            .iter()
            .filter(|e| e.value().tags.iter().any(|t| t == "cloud"))
            .map(|e| (e.key().clone(), e.node_id.clone()))
            .collect();
        for (id, owner) in cloud_task_ids {
            state.remove_remote_task(&id, &owner);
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
        let _sync_guard = self.sync_lock.lock().await;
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
                if let Ok(rows) = resp.json::<Vec<Value>>() {
                    for r in rows {
                        if let Some((board, remote_updated_ms)) = parse_cloud_board_row(&r) {
                            remote_board_ids.insert(board.id.clone());
                            let locally_dirty = self.dirty_boards.contains_key(&board.id);
                            if !locally_dirty
                                && (last_sync_ms == 0 || remote_updated_ms > last_sync_ms)
                            {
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

        // Read the generation BEFORE taking the uploaded board snapshot.
        let boards_generation = self.boards_dirty_gen.load(Ordering::Acquire);
        let boards_pending = boards_generation != self.boards_synced_gen.load(Ordering::Acquire);
        let boards_to_upload: Vec<BoardConfig> = state
            .snapshot_boards()
            .into_iter()
            .filter(|b| {
                (boards_pending && self.dirty_boards.contains_key(&b.id))
                    || !remote_board_ids.contains(&b.id)
            })
            .collect();
        let boards_rows: Vec<Value> = boards_to_upload
            .iter()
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
            self.postgrest_upsert(
                &sess,
                "lian_boards",
                "user_id,board_id",
                Value::Array(boards_rows),
            )
            .await?;
        }
        // Conditional removal cannot erase a newer edit made during the upload.
        for board in boards_to_upload {
            self.dirty_boards
                .remove_if(&board.id, |_, generation| *generation <= boards_generation);
        }
        self.boards_synced_gen
            .store(boards_generation, Ordering::Release);

        // 3. Dirty-set batch sync for local task summaries (`lian_task_snapshots` — `raw` strictly excluded!)
        let need_full_resync = self.full_task_resync.swap(false, Ordering::AcqRel)
            || !self.status().realtime_connected;

        let mut dirty_upsert_ids: HashSet<String> =
            self.dirty_tasks.iter().map(|e| e.key().clone()).collect();
        for id in &dirty_upsert_ids {
            self.dirty_tasks.remove(id);
        }

        let mut delete_ids: HashSet<String> =
            self.deleted_tasks.iter().map(|e| e.key().clone()).collect();
        for id in &delete_ids {
            self.deleted_tasks.remove(id);
        }

        let mut task_rows: Vec<Value> = Vec::new();
        let mut synced_hashes: Vec<(String, u64)> = Vec::new();

        if need_full_resync {
            let local_tasks = state.snapshot_local_tasks();
            let active_local_ids: HashSet<String> =
                local_tasks.iter().map(|t| t.id.clone()).collect();

            for t in &local_tasks {
                let s = CloudTaskSummary::from_task(t);
                let h = cloud_summary_hash(&s);
                let changed = self
                    .last_synced_hashes
                    .get(&s.id)
                    .map(|prev| *prev != h)
                    .unwrap_or(true);
                if changed || dirty_upsert_ids.contains(&s.id) {
                    synced_hashes.push((s.id.clone(), h));
                    task_rows.push(cloud_task_row_json(&sess.user_id, &s));
                }
            }

            // Any previously synced task no longer present locally must be deleted.
            for entry in self.last_synced_hashes.iter() {
                if !active_local_ids.contains(entry.key()) {
                    delete_ids.insert(entry.key().clone());
                }
            }

            if !task_rows.is_empty() {
                if let Err(e) = self
                    .postgrest_upsert(
                        &sess,
                        "lian_task_snapshots",
                        "user_id,node_id,task_id",
                        Value::Array(task_rows),
                    )
                    .await
                {
                    self.mark_full_resync();
                    for id in delete_ids {
                        self.deleted_tasks.insert(id);
                    }
                    return Err(e);
                }
                for (id, h) in synced_hashes {
                    self.last_synced_hashes.insert(id, h);
                }
            }

            // Reconcile remote stale snapshot rows for this local node in a single bulk DELETE.
            if !self
                .prune_stale_local_snapshots(&sess, &state.node.node_id, &active_local_ids)
                .await
            {
                for id in delete_ids {
                    self.deleted_tasks.insert(id);
                }
                self.mark_full_resync();
                anyhow::bail!(
                    "PostgREST local task snapshot prune failed; queued deletes retained"
                );
            }
            for id in &delete_ids {
                self.last_synced_hashes.remove(id);
            }
        } else {
            // Incremental dirty-set path: only upsert dirty tasks and bulk-delete removed tasks.
            let mut failed_upserts = Vec::new();
            for id in dirty_upsert_ids.drain() {
                if let Some(t) = state.tasks.get(&id) {
                    if t.node_id != state.node.node_id {
                        continue;
                    }
                    let s = CloudTaskSummary::from_task(t.value());
                    let h = cloud_summary_hash(&s);
                    let changed = self
                        .last_synced_hashes
                        .get(&s.id)
                        .map(|prev| *prev != h)
                        .unwrap_or(true);
                    if changed {
                        failed_upserts.push(s.id.clone());
                        synced_hashes.push((s.id.clone(), h));
                        task_rows.push(cloud_task_row_json(&sess.user_id, &s));
                    }
                } else {
                    delete_ids.insert(id);
                }
            }

            if !task_rows.is_empty() {
                if let Err(e) = self
                    .postgrest_upsert(
                        &sess,
                        "lian_task_snapshots",
                        "user_id,node_id,task_id",
                        Value::Array(task_rows),
                    )
                    .await
                {
                    for id in failed_upserts {
                        self.dirty_tasks.insert(id);
                    }
                    for id in delete_ids {
                        self.deleted_tasks.insert(id);
                    }
                    return Err(e);
                }
                for (id, h) in synced_hashes {
                    self.last_synced_hashes.insert(id, h);
                }
            }

            if !delete_ids.is_empty() {
                let to_delete: Vec<String> = delete_ids.into_iter().collect();
                if self
                    .bulk_delete_local_snapshots(&sess, &state.node.node_id, &to_delete)
                    .await
                {
                    for id in &to_delete {
                        self.last_synced_hashes.remove(id);
                    }
                } else {
                    for id in to_delete {
                        self.deleted_tasks.insert(id);
                    }
                }
            }
        }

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
                if let Ok(rows) = resp.json::<Vec<Value>>() {
                    cloud_node_count = rows.len();
                    let mut seen_cloud_nodes = HashSet::new();
                    let mut nodes_changed = false;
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
                            os: r
                                .get("os")
                                .and_then(|v| v.as_str())
                                .unwrap_or("unknown")
                                .into(),
                            arch: r
                                .get("arch")
                                .and_then(|v| v.as_str())
                                .unwrap_or("unknown")
                                .into(),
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
                            permission: r
                                .get("permission")
                                .and_then(Value::as_str)
                                .map(PeerPermission::parse)
                                .unwrap_or_default(),
                        };
                        let changed = state
                            .remote_nodes
                            .get(nid)
                            .map(|existing| !node_info_eq(existing.value(), &rn))
                            .unwrap_or(true);
                        if changed {
                            state.remote_nodes.insert(nid.to_string(), rn);
                            nodes_changed = true;
                        }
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
                        if state.remote_nodes.remove(&nid).is_some() {
                            nodes_changed = true;
                        }
                    }
                    if nodes_changed {
                        state.broadcast_nodes();
                    }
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
                if let Ok(rows) = resp.json::<Vec<Value>>() {
                    let mut seen_remote_task_ids = HashSet::new();
                    for r in rows {
                        let nid = r.get("node_id").and_then(|v| v.as_str()).unwrap_or("");
                        if nid.is_empty() || state.peer_senders.contains_key(nid) {
                            continue;
                        }
                        if let Some(task) = parse_cloud_task_row(&r) {
                            let id = task.id.clone();
                            if state.upsert_remote_task(task, nid) {
                                seen_remote_task_ids.insert(id);
                            }
                        }
                    }
                    // Prune stale cloud tasks that disappeared from Supabase
                    let stale_cloud_tasks: Vec<(String, String)> = state
                        .tasks
                        .iter()
                        .filter(|e| {
                            e.value().node_id != state.node.node_id
                                && e.value().tags.iter().any(|t| t == "cloud")
                                && !state.peer_senders.contains_key(&e.value().node_id)
                                && !seen_remote_task_ids.contains(e.key())
                        })
                        .map(|e| (e.key().clone(), e.node_id.clone()))
                        .collect();
                    for (tid, owner) in stale_cloud_tasks {
                        state.remove_remote_task(&tid, &owner);
                    }
                }
            }
        }

        // 5. Process any durable pending action requests targeting this node
        self.process_pending_actions(state, &sess).await;

        let mut status_changed = false;
        if let Ok(mut st) = self.status.write() {
            let prev = (
                st.authenticated,
                st.realtime_connected,
                st.cloud_node_count,
                st.last_error.clone(),
            );
            st.last_sync_at = Some(now_ms());
            st.last_error = None;
            st.cloud_node_count = cloud_node_count;
            let next = (
                st.authenticated,
                st.realtime_connected,
                st.cloud_node_count,
                st.last_error.clone(),
            );
            status_changed = prev != next;
        }
        if status_changed {
            self.broadcast_status(state);
        }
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

        let rows: Vec<Value> = match resp.json() {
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

            if row.get("target_node_id").and_then(Value::as_str) != Some(&state.node.node_id) {
                continue;
            }
            let Some(res) = self
                .handle_remote_action_once(state, &sess.user_id, req_id, task_id, action_id)
                .await
            else {
                continue; // In-flight Broadcast owns this request; acknowledge next sync.
            };
            if let Ok(guard) = self.rt_outbound.read() {
                if let Some(tx) = guard.as_ref() {
                    let _ = tx.send(json!({ "event": "action_result", "payload": res }));
                }
            }

            let patch_url = format!(
                "{}/rest/v1/lian_action_requests?id=eq.{req_id}",
                sess.supabase_url
            );
            let _ = with_json_body(
                self.http
                    .patch(&patch_url)
                    .header("apikey", &sess.anon_key)
                    .bearer_auth(&sess.access_token),
                &json!({
                    "status": if res.ok { "completed" } else { "failed" },
                    "result_ok": res.ok,
                    "result_message": res.message,
                    "completed_at": iso_now(),
                }),
            )
            .send()
            .await;
        }
    }

    async fn prune_stale_local_snapshots(
        &self,
        sess: &CloudSession,
        local_node_id: &str,
        active_ids: &HashSet<String>,
    ) -> bool {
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
            _ => return false,
        };
        let rows: Vec<Value> = match resp.json() {
            Ok(v) => v,
            Err(_) => return false,
        };
        let stale_ids: Vec<String> = rows
            .into_iter()
            .filter_map(|row| {
                row.get("task_id")
                    .and_then(|v| v.as_str())
                    .map(String::from)
            })
            .filter(|tid| !active_ids.contains(tid))
            .collect();

        if self
            .bulk_delete_local_snapshots(sess, local_node_id, &stale_ids)
            .await
        {
            true
        } else {
            // Include rows discovered remotely, not just IDs from this process's queue.
            for id in stale_ids {
                self.deleted_tasks.insert(id);
            }
            false
        }
    }

    async fn bulk_delete_local_snapshots(
        &self,
        sess: &CloudSession,
        local_node_id: &str,
        ids: &[String],
    ) -> bool {
        if ids.is_empty() {
            return true;
        }
        let mut all_ok = true;
        for chunk in ids.chunks(BULK_DELETE_CHUNK_SIZE) {
            let in_expr = encode_postgrest_in_list(chunk);
            let ok = self
                .http
                .delete(format!("{}/rest/v1/lian_task_snapshots", sess.supabase_url))
                .header("apikey", &sess.anon_key)
                .bearer_auth(&sess.access_token)
                .query(&[
                    ("user_id", format!("eq.{}", sess.user_id)),
                    ("node_id", format!("eq.{local_node_id}")),
                    ("task_id", in_expr),
                ])
                .send()
                .await
                .map(|r| r.status().is_success())
                .unwrap_or(false);
            if !ok {
                all_ok = false;
            }
        }
        all_ok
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
        let resp = with_json_body(
            self.http
                .post(&url)
                .header("apikey", &sess.anon_key)
                .bearer_auth(&sess.access_token)
                .header("Prefer", "resolution=merge-duplicates,return=minimal"),
            &body,
        )
        .send()
        .await?;
        if !resp.status().is_success() {
            let code = resp.status();
            let txt = resp.text();
            anyhow::bail!("PostgREST {table} upsert failed ({code}): {txt}");
        }
        Ok(())
    }

    async fn ensure_fresh_session(&self, state: &Arc<AppState>) -> Result<CloudSession> {
        let sess = self.current_session().context("No active cloud session")?;
        validate_supabase_url(&sess.supabase_url)?;

        // Refresh if within 2 minutes of expiry
        if !sess.refresh_token.is_empty() && now_ms() + 120_000 >= sess.expires_at {
            let url = format!(
                "{}/auth/v1/token?grant_type=refresh_token",
                sess.supabase_url
            );
            if let Ok(resp) = with_json_body(
                self.http.post(&url).header("apikey", &sess.anon_key),
                &json!({ "refresh_token": sess.refresh_token }),
            )
            .send()
            .await
            {
                if resp.status().is_success() {
                    if let Ok(body) = resp.json::<Value>() {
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
                            self.persist_session(state, &refreshed).await?;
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

        // Worker 1: Periodic Control Plane Sync (15s), with immediate reconnect catch-up.
        let st_sync = Arc::clone(state);
        let h_sync = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(15)) => {}
                    _ = st_sync.cloud.sync_requested.notified() => {}
                }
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

    async fn persist_session(&self, state: &Arc<AppState>, session: &CloudSession) -> Result<()> {
        let json = serde_json::to_string(session)?;
        // Persist sensitive tokens (`access_token`, `refresh_token`) in SecretStore (OS Keychain / 0600 fallback)
        // on a blocking thread so keychain CLI subprocesses never stall Tokio workers.
        let st = Arc::clone(state);
        tokio::task::spawn_blocking(move || st.secrets.try_set(SECRET_CLOUD_SESSION, &json))
            .await
            .context("SecretStore persistence worker failed")??;
        // Never strip legacy tokens until the new secret is durably persisted.
        let db = state
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("database mutex poisoned"))?;
        save_session_non_secret_meta(&db, session)?;
        db.delete_meta(META_CLOUD_SESSION_LEGACY)?;
        Ok(())
    }

    fn set_realtime_connected(&self, state: &AppState, val: bool) {
        let mut changed = false;
        if let Ok(mut st) = self.status.write() {
            if st.realtime_connected != val {
                st.realtime_connected = val;
                changed = true;
            }
        }
        if changed {
            if val {
                // Broadcast has no automatic replay: reconcile the disconnect window now.
                self.mark_full_resync();
                self.sync_requested.notify_one();
            }
            self.broadcast_status(state);
        }
    }

    fn set_error(&self, state: &AppState, err: Option<String>) {
        let mut changed = false;
        if let Ok(mut st) = self.status.write() {
            if st.last_error != err {
                st.last_error = err;
                changed = true;
            }
        }
        if changed {
            self.broadcast_status(state);
        }
    }

    fn broadcast_status(&self, state: &AppState) {
        state.broadcast(WsServerFrame::CloudUpdated {
            cloud: self.status(),
        });
    }
}

/// Mirror `/v1/decisions/:id/resolve` without sending local payload/raw to the cloud.
async fn resolve_cloud_decision(
    state: &Arc<AppState>,
    id: &str,
    option_id: &str,
    relay_action_id: &str,
) -> ActionResult {
    let task = state
        .tasks
        .iter()
        .find(|task| {
            task.node_id == state.node.node_id
                && task
                    .decision
                    .as_ref()
                    .is_some_and(|decision| decision.id == id)
        })
        .map(|task| task.value().clone())
        .or_else(|| {
            state
                .tasks
                .get(id)
                .filter(|task| task.node_id == state.node.node_id && task.decision.is_some())
                .map(|task| task.value().clone())
        });
    let failure = |task_id: String, message: String| ActionResult {
        ok: false,
        task_id,
        action_id: relay_action_id.into(),
        message,
    };
    let Some(task) = task else {
        return failure(id.into(), "Decision not found on this node".into());
    };
    let option = task.decision.as_ref().and_then(|decision| {
        decision
            .options
            .iter()
            .find(|option| option.id == option_id)
    });
    let dismissing = matches!(option_id, "reject" | "dismiss" | "cancel");
    if option.is_none() && !dismissing {
        return failure(task.id, "Unknown decision option".into());
    }
    let guardrail_pause = option_id == "pause"
        && task
            .decision
            .as_ref()
            .is_some_and(|decision| decision.id.starts_with("guardrail:"));
    let focus_message = if option_id == "focus" || guardrail_pause {
        let (focused, message) = crate::focus::focus_task(&task).await;
        if !focused {
            // A failed terminal jump leaves the same prompt visible and waiting for input.
            let decision_id = task.decision.as_ref().map(|decision| &decision.id);
            state.mutate_task(&task.id, |current| {
                let mut current = current?;
                if current.node_id != state.node.node_id
                    || current.decision.as_ref().map(|decision| &decision.id) != decision_id
                {
                    return None;
                }
                current.status = TaskStatus::WaitingInput;
                current.severity = TaskStatus::WaitingInput.default_severity();
                current.badge = TaskStatus::WaitingInput.as_str().into();
                Some(current)
            });
            return failure(task.id, message);
        }
        Some(message)
    } else {
        None
    };
    let task_id = task.id.clone();
    let decision_id = task.decision.as_ref().map(|decision| &decision.id);
    // Re-read at commit time; never hold the mutation gate across focus/plugin awaits.
    let resolved = state.mutate_task(&task_id, |current| {
        let mut task = current?;
        if task.node_id != state.node.node_id {
            return None;
        }
        let decision = task.decision.as_ref()?;
        if Some(&decision.id) != decision_id {
            return None;
        }
        let option = decision
            .options
            .iter()
            .find(|option| option.id == option_id);
        if option.is_none() && !dismissing {
            return None;
        }
        task.status = if guardrail_pause {
            TaskStatus::WaitingInput
        } else if dismissing || option.is_some_and(|option| option.danger) {
            TaskStatus::Idle
        } else {
            TaskStatus::Running
        };
        task.severity = task.status.default_severity();
        task.badge = task.status.as_str().into();
        let resolution = format!("{} — {option_id}", decision.question);
        if !task.payload.is_object() {
            task.payload = json!({});
        }
        if !task.payload.get("_meta").is_some_and(Value::is_object) {
            task.payload["_meta"] = json!({});
        }
        task.payload["_meta"]["decision_resolution"] = json!(resolution);
        task.payload["_meta"]["decision_resolved_at"] = json!(now_ms());
        task.decision = None;
        task.updated_at = now_ms();
        Some(task)
    });
    let Some(resolved) = resolved else {
        return failure(task_id, "Decision is no longer available".into());
    };
    let plugin_action_id = format!("decision:{option_id}");
    let forwarded = state
        .plugins
        .send_action(&resolved.source_id, &task_id, &plugin_action_id)
        .await;
    let mut message = if guardrail_pause {
        "Focused terminal — pause or inspect the agent there".into()
    } else {
        format!("Resolved decision with `{option_id}`")
    };
    if let Some(focus_message) = focus_message {
        message.push_str(" · ");
        message.push_str(&focus_message);
    }
    if forwarded {
        message.push_str(" · forwarded to plugin");
    }
    ActionResult {
        ok: true,
        task_id,
        action_id: relay_action_id.into(),
        message,
    }
}

fn with_json_body(req: RequestBuilder, body: &Value) -> RequestBuilder {
    req.json_body(body)
}

fn validate_supabase_url(base: &str) -> Result<()> {
    let url = url::Url::parse(base).context("Invalid Supabase URL")?;
    anyhow::ensure!(secure_http_url(&url) && url.query().is_none() && url.fragment().is_none(),
        "Supabase URL must use https:// (http:// is only allowed for localhost, 127.0.0.1, or [::1]); credentials/query/fragment are not allowed");
    Ok(())
}

fn is_http_loopback_base(base: &str) -> bool {
    url::Url::parse(base).is_ok_and(|url| url.scheme() == "http" && secure_http_url(&url))
}

fn node_info_eq(a: &NodeInfo, b: &NodeInfo) -> bool {
    a.node_id == b.node_id
        && a.hostname == b.hostname
        && a.os == b.os
        && a.arch == b.arch
        && a.version == b.version
        && a.online == b.online
        && a.is_local == b.is_local
        && a.public_key == b.public_key
        && a.address == b.address
        && a.permission == b.permission
}

fn save_session_non_secret_meta(db: &Db, session: &CloudSession) -> Result<()> {
    let meta = json!({
        "supabase_url": session.supabase_url,
        "cloud_web_url": session.cloud_web_url,
        "user_id": session.user_id,
        "email": session.email,
        "expires_at": session.expires_at,
        "include_raw": session.include_raw,
    });
    db.set_meta(META_CLOUD_SESSION_META, &meta.to_string())
}

fn cloud_task_row_json(user_id: &str, s: &CloudTaskSummary) -> Value {
    json!({
        "user_id": user_id,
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
        "space_id": s.space_id,
        "artifacts_json": s.artifacts,
        "decision_json": s.decision,
        "telemetry_json": s.telemetry,
        "context_capsule_id": s.context_capsule_id,
    })
}

fn cloud_summary_hash(s: &CloudTaskSummary) -> u64 {
    let mut h = DefaultHasher::new();
    s.id.hash(&mut h);
    s.node_id.hash(&mut h);
    s.source_id.hash(&mut h);
    s.parent_id.hash(&mut h);
    s.kind.hash(&mut h);
    s.title.hash(&mut h);
    s.status.as_str().hash(&mut h);
    std::mem::discriminant(&s.severity).hash(&mut h);
    s.badge.hash(&mut h);
    s.summary.hash(&mut h);
    s.tags.hash(&mut h);
    s.metrics.len().hash(&mut h);
    for m in &s.metrics {
        m.label.hash(&mut h);
        m.value.hash(&mut h);
        m.unit.hash(&mut h);
        m.tone.hash(&mut h);
    }
    s.actions.len().hash(&mut h);
    for a in &s.actions {
        a.id.hash(&mut h);
        a.label.hash(&mut h);
        a.kind.hash(&mut h);
        a.danger.hash(&mut h);
    }
    s.space_id.hash(&mut h);
    s.context_capsule_id.hash(&mut h);
    // Hash every outcome field (including previews, archived flags and decision options),
    // but not volatile task timestamps or the local-only payload/raw output.
    serde_json::to_vec(&(&s.artifacts, &s.decision, &s.telemetry))
        .expect("cloud outcomes serialize")
        .hash(&mut h);
    h.finish()
}

/// Ordinary sysinfo ticks stay local; independently published V2 outcomes still relay.
fn sysinfo_outcome_changed(task: &TaskItem, hashes: &mut HashMap<String, u64>) -> bool {
    if task.space_id.is_none()
        && task.artifacts.is_empty()
        && task.decision.is_none()
        && task.telemetry.is_none()
        && task.context_capsule_id.is_none()
    {
        // Emit once when the last outcome disappears, without allocating on idle ticks.
        return hashes.remove(&task.id).is_some();
    }
    let mut hash = DefaultHasher::new();
    serde_json::to_vec(&(
        &task.space_id,
        &task.artifacts,
        &task.decision,
        &task.telemetry,
        &task.context_capsule_id,
    ))
    .expect("cloud outcomes serialize")
    .hash(&mut hash);
    let hash = hash.finish();
    hashes
        .insert(task.id.clone(), hash)
        .is_none_or(|previous| previous != hash)
}

fn encode_postgrest_in_list(ids: &[String]) -> String {
    let quoted: Vec<String> = ids
        .iter()
        .map(|id| {
            let escaped = id.replace('\\', "\\\\").replace('"', "\\\"");
            format!("\"{escaped}\"")
        })
        .collect();
    format!("in.({})", quoted.join(","))
}

/// Live Data Plane: Phoenix WebSocket to Supabase Realtime Broadcast channel `realtime:lian:user:<uid>`.
async fn run_realtime_session(state: &Arc<AppState>, sess: &CloudSession) -> Result<()> {
    validate_supabase_url(&sess.supabase_url)?;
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
                "private": true,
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
    let mut sysinfo_outcome_hashes = HashMap::new();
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
            frame_res = rx.recv() => {
                match frame_res {
                    Ok(WsServerFrame::TaskUpsert { task }) if task.node_id == local_node_id => {
                        local_task_ids.insert(task.id.clone());
                        state.cloud.deleted_tasks.remove(&task.id);
                        state.cloud.dirty_tasks.insert(task.id.clone());

                        // Suppress sysinfo metric ticks, not V2 outcome changes or decision removal.
                        if task.source_id != "sysinfo" || sysinfo_outcome_changed(&task, &mut sysinfo_outcome_hashes) {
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
                    }
                    Ok(WsServerFrame::TaskRemove { id }) if local_task_ids.remove(&id) => {
                        let had_outcomes = sysinfo_outcome_hashes.remove(&id).is_some();
                        state.cloud.dirty_tasks.remove(&id);
                        state.cloud.deleted_tasks.insert(id.clone());
                        if !id.starts_with("sysinfo:") || had_outcomes {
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
                    }
                    Ok(WsServerFrame::BoardUpdated { board }) => {
                        // Avoid echoing back a board update we just applied from Supabase
                        if state.cloud.cloud_applied_boards.remove(&board.id).is_none() {
                            state.cloud.mark_board_dirty(&board.id);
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
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        debug!("Cloud Realtime receiver lagged by {} frames; scheduling full resync", skipped);
                        state.cloud.mark_full_resync();
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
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
                            } else if ev_name == Some("broadcast") && v.get("topic").and_then(Value::as_str) == Some(topic.as_str())
                                && state.cloud.status().realtime_connected {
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
                                                    let owner = t.node_id.clone();
                                                    if !state.upsert_remote_task(t, &owner) {
                                                        warn!("Rejected cloud task ID owned by local/different node");
                                                    }
                                                }
                                            }
                                        }
                                        "task_remove" => {
                                            if let Some(id) = inner_payload.get("id").and_then(|x| x.as_str()) {
                                                let nid = inner_payload.get("node_id").and_then(|x| x.as_str()).unwrap_or("");
                                                if !state.peer_senders.contains_key(nid) {
                                                    state.remove_remote_task(id, nid);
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
                                                state.broadcast(WsServerFrame::ActionResult { result: res });
                                            }
                                        }
                                        "remote_action" | "invoke_action" => {
                                            let target = inner_payload.get("target_node_id").and_then(|x| x.as_str()).unwrap_or("");
                                            if target == local_node_id {
                                                let task_id = inner_payload.get("task_id").and_then(|x| x.as_str()).unwrap_or("");
                                                let action_id = inner_payload.get("action_id").and_then(|x| x.as_str()).unwrap_or("");
                                                let Some(request_id) = inner_payload.get("request_id").and_then(Value::as_str) else {
                                                    // Legacy UI sends no unique invocation identity. Its durable
                                                    // queue row is authoritative; never execute both transports.
                                                    state.cloud.sync_requested.notify_one();
                                                    continue;
                                                };
                                                let Some(res) = state.cloud.handle_remote_action_once(state, &sess.user_id, request_id, task_id, action_id).await else {
                                                    continue;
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
        parent_id: r
            .get("parent_id")
            .and_then(|v| v.as_str())
            .map(String::from),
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
        space_id: r.get("space_id").and_then(Value::as_str).map(String::from),
        artifacts: r
            .get("artifacts_json")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default(),
        decision: r
            .get("decision_json")
            .and_then(|v| serde_json::from_value(v.clone()).ok()),
        telemetry: r
            .get("telemetry_json")
            .and_then(|v| serde_json::from_value(v.clone()).ok()),
        context_capsule_id: r
            .get("context_capsule_id")
            .and_then(Value::as_str)
            .map(String::from),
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

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Full zero-dependency RFC3339 timestamp parser returning Unix epoch milliseconds.
/// Supports `Z`/`z`, `±HH:MM` (plus Postgres `±HH` / `±HHMM`), fractional seconds, and leap years.
pub(crate) fn parse_rfc3339_ms(raw: &str) -> Option<i64> {
    let s = raw.trim();
    let b = s.as_bytes();
    if b.len() < 20 {
        return None;
    }
    if b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b'T' | b't' | b' ')
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }

    let y: i64 = s.get(0..4)?.parse().ok()?;
    let m: i64 = s.get(5..7)?.parse().ok()?;
    let d: i64 = s.get(8..10)?.parse().ok()?;
    let hh: i64 = s.get(11..13)?.parse().ok()?;
    let mm: i64 = s.get(14..16)?.parse().ok()?;
    let ss: i64 = s.get(17..19)?.parse().ok()?;

    if !(1..=12).contains(&m) {
        return None;
    }
    let max_d = days_in_month(y, m);
    if !(1..=max_d).contains(&d) {
        return None;
    }
    if !(0..=23).contains(&hh) || !(0..=59).contains(&mm) || !(0..=60).contains(&ss) {
        return None;
    }

    let mut pos = 19usize;
    let mut frac_ms: i64 = 0;

    // Optional fractional seconds (`.` or `,` followed by 1+ ASCII digits).
    if pos < b.len() && (b[pos] == b'.' || b[pos] == b',') {
        pos += 1;
        let frac_start = pos;
        let mut scale = 100i64;
        while pos < b.len() && b[pos].is_ascii_digit() {
            if scale > 0 {
                frac_ms += ((b[pos] - b'0') as i64) * scale;
                scale /= 10;
            }
            pos += 1;
        }
        if pos == frac_start {
            return None;
        }
    }

    // Required timezone designator: `Z`/`z`, `±HH:MM`, `±HHMM`, or Postgres `±HH`.
    let tz = s.get(pos..)?;
    let offset_secs: i64 = match tz {
        "Z" | "z" => 0,
        _ => {
            let tz_bytes = tz.as_bytes();
            let sign: i64 = match *tz_bytes.first()? {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let rest = &tz[1..];
            let (tz_h, tz_m): (i64, i64) = if rest.len() == 5 && rest.as_bytes()[2] == b':' {
                (rest[0..2].parse().ok()?, rest[3..5].parse().ok()?)
            } else if rest.len() == 4 {
                (rest[0..2].parse().ok()?, rest[2..4].parse().ok()?)
            } else if rest.len() == 2 {
                (rest[0..2].parse().ok()?, 0)
            } else {
                return None;
            };
            if !(0..=23).contains(&tz_h) || !(0..=59).contains(&tz_m) {
                return None;
            }
            sign * (tz_h * 3600 + tz_m * 60)
        }
    };

    // Howard Hinnant days-from-civil (exact across Gregorian leap-year rules).
    let y_adj = if m <= 2 { y - 1 } else { y };
    let era = if y_adj >= 0 { y_adj } else { y_adj - 399 } / 400;
    let yoe = (y_adj - era * 400) as u64;
    let mp = (if m > 2 { m - 3 } else { m + 9 }) as u64;
    let doy = (153 * mp + 2) / 5 + (d as u64) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + (doe as i64) - 719_468;

    let utc_secs = days
        .checked_mul(86_400)?
        .checked_add(hh * 3600 + mm * 60 + ss.min(59))?
        .checked_sub(offset_secs)?;
    utc_secs.checked_mul(1000)?.checked_add(frac_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome_task() -> TaskItem {
        serde_json::from_value(json!({
            "id": "task", "node_id": "node", "source_id": "agent", "kind": "agent",
            "title": "Review", "status": "waiting_input", "severity": "attention",
            "badge": "waiting_input", "summary": "Ready", "updated_at": 10,
            "raw": "private stdout", "payload": {"stdout": "private payload"},
            "space_id": "demo", "context_capsule_id": "capsule",
            "artifacts": [{"id": "report", "task_id": "task", "kind": "file",
                "title": "Report", "summary": "Two changes", "uri": "file:///report.md",
                "preview": {"lines": 2}, "archived": false, "created_at": 9}],
            "decision": {"id": "guardrail:task", "question": "Proceed?",
                "options": [{"id": "approve", "label": "Approve"}], "created_at": 8},
            "telemetry": {"model": "agent-model", "cost_usd": 0.25}
        }))
        .unwrap()
    }

    #[test]
    fn supabase_urls_require_https_except_exact_loopback() {
        for url in [
            "https://project.supabase.co",
            "http://localhost:54321",
            "http://127.0.0.1:54321",
            "http://[::1]:54321",
        ] {
            assert!(validate_supabase_url(url).is_ok(), "{url}");
        }
        for url in [
            "http://project.supabase.co",
            "http://localhost.evil.test",
            "http://127.0.0.1.evil.test",
            "http://localhost@evil.test",
            "http://192.168.1.2:54321",
            "ftp://localhost",
            "https://example.test?next=http://evil.test",
            "https://example.test/#fragment",
        ] {
            assert!(validate_supabase_url(url).is_err(), "{url}");
        }
    }

    #[test]
    fn action_seen_deduplicates_both_transports_without_suppressing_new_requests() {
        let mut seen = ActionSeen::default();
        assert!(matches!(seen.claim("user:request-1"), ActionClaim::New));
        assert!(matches!(seen.claim("user:request-1"), ActionClaim::Pending));
        let result = ActionResult {
            ok: true,
            task_id: "task".into(),
            action_id: "refresh".into(),
            message: "executed".into(),
        };
        seen.complete("user:request-1".into(), result);
        assert!(
            matches!(seen.claim("user:request-1"), ActionClaim::Completed(result) if result.ok)
        );
        assert!(matches!(seen.claim("user:request-2"), ActionClaim::New));
        // A bounded cache evicts completed history, never an in-flight request.
        for index in 0..ACTION_SEEN_LIMIT {
            let id = format!("user:completed-{index}");
            assert!(matches!(seen.claim(&id), ActionClaim::New));
            seen.complete(
                id,
                ActionResult {
                    ok: true,
                    task_id: "task".into(),
                    action_id: "refresh".into(),
                    message: String::new(),
                },
            );
        }
        assert_eq!(seen.results.len(), ACTION_SEEN_LIMIT);
        assert!(matches!(seen.claim("user:request-2"), ActionClaim::Pending));
    }

    #[test]
    fn outcome_relay_parses_exact_frontend_formats_and_colon_ids() {
        assert_eq!(
            parse_outcome_relay_action("decision_resolve:guardrail:claude-code:task:approve")
                .unwrap(),
            Some(OutcomeRelayAction::ResolveDecision {
                decision_id: "guardrail:claude-code:task",
                option_id: "approve"
            })
        );
        for (action, archived) in [
            ("artifact_archive:report:task", true),
            ("artifact_restore:report:task", false),
        ] {
            assert_eq!(
                parse_outcome_relay_action(action).unwrap(),
                Some(OutcomeRelayAction::ArchiveArtifact {
                    artifact_id: "report:task",
                    archived
                })
            );
        }
        for action in [
            "decision_resolve:",
            "decision_resolve:task",
            "decision_resolve::approve",
            "decision_resolve:task:",
            "decision_resolve:task: ",
            "artifact_archive:",
            "artifact_restore: ",
        ] {
            assert!(
                parse_outcome_relay_action(action).is_err(),
                "{action} must be rejected"
            );
        }
        assert_eq!(parse_outcome_relay_action("refresh").unwrap(), None);
    }

    #[test]
    fn cloud_row_and_realtime_payload_preserve_outcomes_and_legacy_defaults() {
        let task = outcome_task();
        let summary = CloudTaskSummary::from_task(&task);
        let row = cloud_task_row_json("user", &summary);
        assert!(!row.to_string().contains("private stdout"));
        assert!(!row.to_string().contains("private payload"));
        assert!(row.get("raw").is_none() && row.get("payload").is_none());
        let restored = parse_cloud_task_row(&row).unwrap();
        assert_eq!(restored.space_id, task.space_id);
        assert_eq!(restored.artifacts, task.artifacts);
        assert_eq!(restored.decision, task.decision);
        assert_eq!(restored.telemetry, task.telemetry);
        assert_eq!(restored.context_capsule_id, task.context_capsule_id);
        assert!(restored.raw.is_none());
        let frame = json!({"type": "broadcast", "event": "task_upsert", "payload": summary});
        let broadcast_task = serde_json::from_value::<CloudTaskSummary>(frame["payload"].clone())
            .unwrap()
            .into_task_item();
        assert_eq!(broadcast_task.artifacts, task.artifacts);
        assert_eq!(broadcast_task.decision, task.decision);
        assert_eq!(broadcast_task.telemetry, task.telemetry);
        assert_eq!(broadcast_task.space_id, task.space_id);
        assert_eq!(broadcast_task.context_capsule_id, task.context_capsule_id);
        assert!(broadcast_task.raw.is_none());

        for value in [
            json!({"task_id": "old", "node_id": "node"}),
            json!({
                "task_id": "old", "node_id": "node", "artifacts_json": null,
                "decision_json": {}, "telemetry_json": "invalid", "space_id": null
            }),
        ] {
            let legacy = parse_cloud_task_row(&value).unwrap();
            assert!(
                legacy.space_id.is_none()
                    && legacy.artifacts.is_empty()
                    && legacy.decision.is_none()
                    && legacy.telemetry.is_none()
                    && legacy.context_capsule_id.is_none()
                    && legacy.raw.is_none()
            );
        }
    }

    #[test]
    fn sysinfo_relays_outcomes_and_removal_without_broadcasting_metric_ticks() {
        let mut task = outcome_task();
        task.source_id = "sysinfo".into();
        let mut hashes = HashMap::new();
        assert!(sysinfo_outcome_changed(&task, &mut hashes));
        task.summary = "CPU 40%".into();
        task.updated_at += 1;
        assert!(!sysinfo_outcome_changed(&task, &mut hashes));
        task.artifacts[0].archived = true;
        assert!(sysinfo_outcome_changed(&task, &mut hashes));
        task.decision = None;
        assert!(sysinfo_outcome_changed(&task, &mut hashes));
        task.space_id = None;
        task.artifacts.clear();
        task.telemetry = None;
        task.context_capsule_id = None;
        assert!(sysinfo_outcome_changed(&task, &mut hashes));
        assert!(!sysinfo_outcome_changed(&task, &mut hashes));
        assert!(hashes.is_empty());
    }

    #[test]
    fn cloud_hash_tracks_all_outcomes_but_ignores_raw_and_task_timestamps() {
        let task = outcome_task();
        let summary = CloudTaskSummary::from_task(&task);
        let initial = cloud_summary_hash(&summary);
        let mut volatile = task.clone();
        volatile.updated_at += 1;
        volatile.raw = Some("new private stdout".into());
        volatile.payload = json!({"other": "private"});
        assert_eq!(
            initial,
            cloud_summary_hash(&CloudTaskSummary::from_task(&volatile))
        );

        let changes: &[fn(&mut CloudTaskSummary)] = &[
            |s| s.space_id = Some("other".into()),
            |s| s.context_capsule_id = Some("other".into()),
            |s| s.artifacts.push(s.artifacts[0].clone()),
            |s| s.artifacts[0].archived = true,
            |s| s.artifacts[0].summary = "Updated".into(),
            |s| s.artifacts[0].uri = None,
            |s| s.artifacts[0].preview = Some(json!({"lines": 3})),
            |s| s.decision = None,
            |s| s.decision.as_mut().unwrap().question = "Updated?".into(),
            |s| s.decision.as_mut().unwrap().options[0].danger = true,
            |s| s.telemetry.as_mut().unwrap().cost_usd = Some(0.5),
        ];
        for change in changes {
            let mut changed = summary.clone();
            change(&mut changed);
            assert_ne!(initial, cloud_summary_hash(&changed));
        }
    }
}
