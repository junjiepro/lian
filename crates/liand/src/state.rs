use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};

use axum::extract::ws::Utf8Bytes;
use dashmap::{DashMap, DashSet};
use lian_core::{
    default_boards, default_sources, now_ms, ActionResult, BoardConfig, NodeInfo, PairInfo,
    PeerConfig, PeerPermission, SourceConfig, TaskItem, TaskStatus, TrustedPeer, WsServerFrame,
    WsTier,
};
use ring::signature::Ed25519KeyPair;
use serde_json::Value;
use tokio::sync::{broadcast, mpsc, oneshot, watch, Notify};
use tracing::debug;

use crate::approvals::ApprovalRegistry;
use crate::cloud::CloudBridge;
use crate::collectors::acp::AcpManager;
use crate::context::ContextManager;
use crate::db::Db;
use crate::explore::ExploreManager;
use crate::guardrails::GuardrailEngine;
use crate::mesh;
use crate::notify;
use crate::plugins::PluginManager;
use crate::secrets::SecretStore;
use crate::spaces::SpaceManager;

/// Lightweight cancellation token backed by `tokio::sync::watch` (zero extra crate).
#[derive(Clone)]
pub struct CancelToken {
    tx: Arc<watch::Sender<bool>>,
    rx: watch::Receiver<bool>,
}

impl CancelToken {
    pub fn new() -> Self {
        let (tx, rx) = watch::channel(false);
        Self {
            tx: Arc::new(tx),
            rx,
        }
    }

    pub fn cancel(&self) {
        let _ = self.tx.send(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.rx.borrow()
    }

    pub async fn cancelled(&mut self) {
        if *self.rx.borrow() {
            return;
        }
        let _ = self.rx.changed().await;
    }
}

/// Pre-serialized zero-copy WS broadcast frame, lazily materialized per tier on first read.
pub struct SerializedBroadcast {
    frame: WsServerFrame,
    badge_json: OnceLock<Utf8Bytes>,
    compact_json: OnceLock<Utf8Bytes>,
    detail_json: OnceLock<Utf8Bytes>,
}

impl SerializedBroadcast {
    pub fn new(frame: WsServerFrame) -> Arc<Self> {
        Arc::new(Self {
            frame,
            badge_json: OnceLock::new(),
            compact_json: OnceLock::new(),
            detail_json: OnceLock::new(),
        })
    }

    pub fn frame(&self) -> &WsServerFrame {
        &self.frame
    }

    pub fn json_for_tier(&self, tier: WsTier) -> Utf8Bytes {
        match tier {
            WsTier::Badge => self
                .badge_json
                .get_or_init(|| serialize_frame_for_tier(&self.frame, WsTier::Badge))
                .clone(),
            WsTier::Compact => self
                .compact_json
                .get_or_init(|| serialize_frame_for_tier(&self.frame, WsTier::Compact))
                .clone(),
            WsTier::Detail => self
                .detail_json
                .get_or_init(|| serialize_frame_for_tier(&self.frame, WsTier::Detail))
                .clone(),
        }
    }
}

/// Strip heavy fields (`raw`, `payload`) according to client subscription tier.
pub fn strip_task_for_tier(task: &TaskItem, tier: WsTier) -> TaskItem {
    match tier {
        WsTier::Detail => task.clone(),
        WsTier::Compact => {
            let mut t = task.clone();
            t.raw = None;
            t
        }
        WsTier::Badge => {
            let mut t = task.clone();
            t.raw = None;
            t.payload = Value::Null;
            t
        }
    }
}

pub fn serialize_frame_for_tier(frame: &WsServerFrame, tier: WsTier) -> Utf8Bytes {
    if tier == WsTier::Detail {
        let json = serde_json::to_string(frame).unwrap_or_default();
        return Utf8Bytes::from(json);
    }
    let stripped = match frame {
        WsServerFrame::TaskUpsert { task } => WsServerFrame::TaskUpsert {
            task: strip_task_for_tier(task, tier),
        },
        WsServerFrame::Snapshot {
            node,
            nodes,
            tasks,
            boards,
            sources,
            plugins,
            spaces,
            peers,
            cloud,
        } => WsServerFrame::Snapshot {
            node: node.clone(),
            nodes: nodes.clone(),
            tasks: tasks.iter().map(|t| strip_task_for_tier(t, tier)).collect(),
            boards: boards.clone(),
            sources: sources.clone(),
            plugins: plugins.clone(),
            spaces: spaces.clone(),
            peers: peers.clone(),
            cloud: cloud.clone(),
        },
        other => other.clone(),
    };
    let json = serde_json::to_string(&stripped).unwrap_or_default();
    Utf8Bytes::from(json)
}

/// Zero-allocation deterministic hash over a `serde_json::Value`.
/// `serde_json::Map` uses `BTreeMap` by default, so object keys iterate in sorted order.
fn hash_json_value(v: &Value, skip_meta: bool, h: &mut impl Hasher) {
    match v {
        Value::Null => {
            0u8.hash(h);
        }
        Value::Bool(b) => {
            1u8.hash(h);
            b.hash(h);
        }
        Value::Number(n) => {
            2u8.hash(h);
            if let Some(u) = n.as_u64() {
                0u8.hash(h);
                u.hash(h);
            } else if let Some(i) = n.as_i64() {
                1u8.hash(h);
                i.hash(h);
            } else if let Some(f) = n.as_f64() {
                2u8.hash(h);
                let bits = if f == 0.0 {
                    0.0f64.to_bits()
                } else {
                    f.to_bits()
                };
                bits.hash(h);
            }
        }
        Value::String(s) => {
            3u8.hash(h);
            s.hash(h);
        }
        Value::Array(arr) => {
            4u8.hash(h);
            arr.len().hash(h);
            for item in arr {
                hash_json_value(item, false, h);
            }
        }
        Value::Object(map) => {
            5u8.hash(h);
            let len = if skip_meta && map.contains_key("_meta") {
                map.len() - 1
            } else {
                map.len()
            };
            len.hash(h);
            for (k, val) in map {
                if skip_meta && k == "_meta" {
                    continue;
                }
                k.hash(h);
                hash_json_value(val, false, h);
            }
        }
    }
}

/// Compute semantic hash over stable task fields (ignoring volatile timestamps and `payload._meta`).
fn task_semantic_hash(task: &TaskItem) -> u64 {
    let mut h = DefaultHasher::new();
    task.id.hash(&mut h);
    task.node_id.hash(&mut h);
    task.source_id.hash(&mut h);
    task.parent_id.hash(&mut h);
    task.kind.hash(&mut h);
    task.title.hash(&mut h);
    task.status.as_str().hash(&mut h);
    std::mem::discriminant(&task.severity).hash(&mut h);
    task.progress.map(f32::to_bits).hash(&mut h);
    task.tags.hash(&mut h);
    task.badge.hash(&mut h);
    task.summary.hash(&mut h);
    for m in &task.metrics {
        m.label.hash(&mut h);
        m.value.hash(&mut h);
        m.unit.hash(&mut h);
        m.tone.hash(&mut h);
    }
    for a in &task.actions {
        a.id.hash(&mut h);
        a.label.hash(&mut h);
        a.kind.hash(&mut h);
        a.danger.hash(&mut h);
    }
    task.space_id.hash(&mut h);
    task.context_capsule_id.hash(&mut h);
    task.artifacts.len().hash(&mut h);
    for artifact in &task.artifacts {
        artifact.id.hash(&mut h);
        artifact.task_id.hash(&mut h);
        artifact.space_id.hash(&mut h);
        artifact.kind.hash(&mut h);
        artifact.title.hash(&mut h);
        artifact.summary.hash(&mut h);
        artifact.uri.hash(&mut h);
        artifact.archived.hash(&mut h);
        artifact.context_capsule_id.hash(&mut h);
        artifact.preview.is_some().hash(&mut h);
        if let Some(preview) = &artifact.preview {
            hash_json_value(preview, false, &mut h);
        }
        artifact.actions.len().hash(&mut h);
        for action in &artifact.actions {
            action.id.hash(&mut h);
            action.label.hash(&mut h);
            action.kind.hash(&mut h);
            action.danger.hash(&mut h);
        }
    }
    task.decision.is_some().hash(&mut h);
    if let Some(decision) = &task.decision {
        decision.id.hash(&mut h);
        decision.question.hash(&mut h);
        decision.evidence.hash(&mut h);
        decision.evidence_image.hash(&mut h);
        decision.blocking_count.hash(&mut h);
        decision.options.len().hash(&mut h);
        for option in &decision.options {
            option.id.hash(&mut h);
            option.label.hash(&mut h);
            option.primary.hash(&mut h);
            option.danger.hash(&mut h);
        }
    }
    task.telemetry.is_some().hash(&mut h);
    if let Some(telemetry) = &task.telemetry {
        telemetry.model.hash(&mut h);
        telemetry.context_used_tokens.hash(&mut h);
        telemetry.context_max_tokens.hash(&mut h);
        telemetry.tool_catalog_tokens.hash(&mut h);
        telemetry.tool_count.hash(&mut h);
        // Suppress floating-point jitter without allocating or serializing telemetry.
        telemetry
            .cost_usd
            .map(|v| (v * 10_000.0).round() as i64)
            .hash(&mut h);
        telemetry
            .cache_hit_ratio
            .map(|v| (v * 10_000.0).round() as i32)
            .hash(&mut h);
        telemetry.current_tool.hash(&mut h);
        telemetry.cwd.hash(&mut h);
        telemetry.git_branch.hash(&mut h);
        telemetry.terminal_hint.hash(&mut h);
    }
    // Focus changes no status, but its receipt must still persist and reach clients.
    task.payload
        .pointer("/_meta/decision_focused_at")
        .and_then(Value::as_i64)
        .hash(&mut h);
    for key in [
        "bidirectional_approval",
        "approval_expires_at",
        "focused_at",
        "stopped_at",
    ] {
        if let Some(value) = task.payload.get("_meta").and_then(|meta| meta.get(key)) {
            hash_json_value(value, false, &mut h);
        }
    }
    // Hash payload excluding volatile top-level `_meta` diagnostic sub-object.
    hash_json_value(&task.payload, true, &mut h);
    h.finish()
}

const MAX_TASK_ARTIFACTS: usize = 32;
const MAX_RETAINED_OUTCOMES: usize = 500;
const OUTCOME_RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1000;

fn is_retained_outcome(task: &TaskItem) -> bool {
    matches!(
        task.status,
        TaskStatus::Succeeded | TaskStatus::Failed | TaskStatus::Idle
    ) && task.decision.is_none()
        && task.payload.get("pinned").and_then(Value::as_bool) != Some(true)
        && task
            .payload
            .pointer("/_meta/pinned")
            .and_then(Value::as_bool)
            != Some(true)
        && !task.matches_tag("pinned")
}

fn cap_task_artifacts(task: &mut TaskItem) {
    while task.artifacts.len() > MAX_TASK_ARTIFACTS {
        let index = task
            .artifacts
            .iter()
            .enumerate()
            .min_by_key(|(_, a)| (!a.archived, !a.inferred, a.created_at))
            .map(|(index, _)| index)
            .unwrap();
        task.artifacts.remove(index);
    }
}

pub struct AppState {
    pub node: NodeInfo,
    pub token: String,
    pub web_bootstrap: Mutex<crate::api::WebBootstrapTokens>,
    pub ws_connections: Arc<tokio::sync::Semaphore>,
    pub signing_key: Ed25519KeyPair,
    pub public_key: String,
    pair_code: RwLock<String>,
    /// Serializes inbound pairing/auth registration with trusted-peer revocation.
    pub peer_auth_gate: Mutex<()>,
    pub listen_host: String,
    pub listen_port: u16,
    pub started_at: i64,
    pub tasks: DashMap<String, TaskItem>,
    /// Serialize commits and read-modify-write outcomes; never held across an await.
    task_mutation_gate: Mutex<()>,
    pub task_hashes: DashMap<String, u64>,
    retained_tasks: DashMap<String, i64>,
    last_retention_sweep: std::sync::atomic::AtomicI64,
    pub dirty_upserts: DashSet<String>,
    pub dirty_deletes: DashSet<String>,
    /// Shared predicate lock + shutdown flag for the zero-idle-wakeup SQLite writer.
    pub db_flush_gate: (Mutex<bool>, Condvar),
    pub boards: DashMap<String, BoardConfig>,
    pub sources: DashMap<String, SourceConfig>,
    /// Per-source cancellation tokens for clean restart/disable of poll/stream loops.
    pub source_tokens: DashMap<String, CancelToken>,
    /// Maps native Claude/Codex session ID -> parent Orca task ID (`orca:<session_id>`).
    pub orca_native_map: DashMap<String, String>,
    /// Alert mute set + last notification timestamps.
    pub muted_tasks: DashSet<String>,
    pub last_notified: DashMap<String, i64>,
    /// Number of active WS clients subscribed to `Detail` tier (controls adaptive sysinfo sleep).
    pub active_detail_subscribers: AtomicUsize,
    pub detail_wake: Arc<Notify>,
    /// L1 + L2 Plugin Manager.
    pub plugins: PluginManager,
    pub spaces: SpaceManager,
    pub explore: ExploreManager,
    pub context: ContextManager,
    pub guardrails: GuardrailEngine,
    pub approvals: Arc<ApprovalRegistry>,
    pub acp: AcpManager,
    pub shutdown_token: CancelToken,
    /// Multi-machine Mesh state (M3).
    pub peers: DashMap<String, PeerConfig>,
    pub trusted_peers: DashMap<String, TrustedPeer>,
    pub remote_nodes: DashMap<String, NodeInfo>,
    pub remote_boards: DashMap<String, Vec<BoardConfig>>,
    pub peer_senders: DashMap<String, mpsc::Sender<lian_core::PeerWireFrame>>,
    pub peer_tasks: DashMap<String, tokio::task::AbortHandle>,
    pub peer_ws_tokens: DashMap<String, Vec<CancelToken>>,
    pub pending_remote_actions: DashMap<String, oneshot::Sender<(bool, String)>>,
    /// Supabase Cloud Sync Bridge (M4).
    pub cloud: CloudBridge,
    #[allow(dead_code)]
    pub secrets: SecretStore,
    pub db: Arc<Mutex<Db>>,
    /// Internal typed frame bus (Mesh / Cloud consumers).
    pub tx: broadcast::Sender<WsServerFrame>,
    /// Pre-serialized zero-copy WS broadcast bus for local API clients.
    pub serialized_tx: broadcast::Sender<Arc<SerializedBroadcast>>,
    pub shutdown: Arc<Notify>,
}

impl AppState {
    pub fn init(db: Db, listen_host: String, listen_port: u16) -> anyhow::Result<Arc<Self>> {
        let secrets = SecretStore::open();
        let node_id = db.get_or_create_meta("node_id", || uuid::Uuid::new_v4().to_string())?;
        let token = db.get_or_create_meta("token", || {
            format!(
                "{}{}",
                uuid::Uuid::new_v4().simple(),
                uuid::Uuid::new_v4().simple()
            )
        })?;
        let pair_code = db.get_or_create_meta("pair_code", || {
            uuid::Uuid::new_v4().simple().to_string()[..12].to_string()
        })?;
        let (signing_key, public_key) = mesh::load_or_create_signing_key(&db, &secrets)?;

        let hostname = hostname::get()
            .ok()
            .and_then(|s| s.into_string().ok())
            .unwrap_or_else(|| "localhost".to_string());

        let node = NodeInfo {
            node_id,
            hostname,
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            online: true,
            is_local: true,
            public_key: Some(public_key.clone()),
            address: Some(format!("http://{listen_host}:{listen_port}")),
            permission: PeerPermission::Admin,
        };

        let mut loaded_boards = db.load_boards()?;
        if loaded_boards.is_empty() {
            let now = now_ms();
            loaded_boards = default_boards();
            for b in &loaded_boards {
                db.save_board(b, now)?;
            }
        }

        let mut loaded_sources = db.load_sources()?;
        if loaded_sources.is_empty() {
            let now = now_ms();
            loaded_sources = default_sources();
            for s in &loaded_sources {
                db.save_source(s, now)?;
            }
        }

        // Load L1 & L2 plugins from `~/.lian/plugins/` and `./plugins/`
        let plugins = PluginManager::new();
        let now = now_ms();
        for (manifest, _path) in plugins.scan_manifests() {
            if !loaded_sources.iter().any(|s| s.id == manifest.id) {
                let src = manifest.to_source_config();
                let _ = db.save_source(&src, now);
                loaded_sources.push(src);
            }
        }
        plugins.sync_enabled_from_sources(&loaded_sources);

        let boards = DashMap::new();
        for b in loaded_boards {
            boards.insert(b.id.clone(), b);
        }

        let sources = DashMap::new();
        for s in loaded_sources {
            sources.insert(s.id.clone(), s);
        }

        let peers = DashMap::new();
        for p in db.load_peers()? {
            peers.insert(p.id.clone(), p);
        }

        let trusted_peers = DashMap::new();
        for tp in db.load_trusted_peers()? {
            trusted_peers.insert(tp.node_id.clone(), tp);
        }

        // Restore non-expired local tasks from SQLite on startup (prune stale Running sessions).
        let tasks = DashMap::new();
        let task_hashes = DashMap::new();
        let retained_tasks = DashMap::new();
        let dirty_upserts = DashSet::new();
        let dirty_deletes = DashSet::new();
        let startup_now = now_ms();
        db.prune_tasks(startup_now)?;
        if let Ok(saved_tasks) = db.load_tasks() {
            for mut t in saved_tasks {
                if t.node_id != node.node_id {
                    continue;
                }
                let expired = t
                    .ttl_ms
                    .map(|ttl| startup_now.saturating_sub(t.updated_at) > ttl as i64)
                    .unwrap_or(false);
                // Stale ephemeral Running/sysinfo tasks older than 2 minutes are pruned on restart.
                let stale_ephemeral = (t.source_id == "sysinfo" || t.status == TaskStatus::Running)
                    && startup_now.saturating_sub(t.updated_at) > 120_000;
                if expired || stale_ephemeral {
                    dirty_deletes.insert(t.id);
                    continue;
                }
                if t.artifacts.len() > MAX_TASK_ARTIFACTS {
                    cap_task_artifacts(&mut t);
                    dirty_upserts.insert(t.id.clone());
                }
                if is_retained_outcome(&t) {
                    retained_tasks.insert(t.id.clone(), t.updated_at);
                }
                let hash = task_semantic_hash(&t);
                task_hashes.insert(t.id.clone(), hash);
                tasks.insert(t.id.clone(), t);
            }
        }

        let spaces = SpaceManager::new(&db)?;
        let explore = ExploreManager::new(&spaces);
        let context = ContextManager::new(&db)?;
        let guardrails = GuardrailEngine::new(&db)?;
        for task in &tasks {
            guardrails.restore_task_cost(task.value());
        }
        for id in dirty_deletes.iter() {
            guardrails.remove_task(id.key());
        }
        let cloud = CloudBridge::load(&db, &secrets);
        let (tx, _) = broadcast::channel(512);
        let (serialized_tx, _) = broadcast::channel(512);

        Ok(Arc::new(Self {
            node,
            token,
            web_bootstrap: Mutex::new(crate::api::WebBootstrapTokens::default()),
            ws_connections: Arc::new(tokio::sync::Semaphore::new(64)),
            signing_key,
            public_key,
            pair_code: RwLock::new(pair_code),
            peer_auth_gate: Mutex::new(()),
            listen_host,
            listen_port,
            started_at: now_ms(),
            tasks,
            task_mutation_gate: Mutex::new(()),
            task_hashes,
            retained_tasks,
            last_retention_sweep: std::sync::atomic::AtomicI64::new(startup_now),
            dirty_upserts,
            dirty_deletes,
            db_flush_gate: (Mutex::new(false), Condvar::new()),
            boards,
            sources,
            source_tokens: DashMap::new(),
            orca_native_map: DashMap::new(),
            muted_tasks: DashSet::new(),
            last_notified: DashMap::new(),
            active_detail_subscribers: AtomicUsize::new(0),
            detail_wake: Arc::new(Notify::new()),
            plugins,
            spaces,
            explore,
            context,
            guardrails,
            approvals: Arc::new(ApprovalRegistry::new()),
            acp: AcpManager::new(),
            shutdown_token: CancelToken::new(),
            peers,
            trusted_peers,
            remote_nodes: DashMap::new(),
            remote_boards: DashMap::new(),
            peer_senders: DashMap::new(),
            peer_tasks: DashMap::new(),
            peer_ws_tokens: DashMap::new(),
            pending_remote_actions: DashMap::new(),
            cloud,
            secrets,
            db: Arc::new(Mutex::new(db)),
            tx,
            serialized_tx,
            shutdown: Arc::new(Notify::new()),
        }))
    }

    /// Sticky cancellation closes admission before graceful HTTP shutdown drains hook waiters.
    pub fn request_shutdown(&self) {
        self.shutdown_token.cancel();
        self.approvals.cancel_all();
        self.acp.shutdown_all();
        self.shutdown.notify_waiters();
        self.shutdown.notify_one();
    }

    pub fn broadcast(&self, frame: WsServerFrame) {
        if self.serialized_tx.receiver_count() > 0 {
            let _ = self
                .serialized_tx
                .send(SerializedBroadcast::new(frame.clone()));
        }
        if self.tx.receiver_count() > 0 {
            let _ = self.tx.send(frame);
        }
    }

    pub fn increment_detail_subscribers(&self) {
        let prev = self
            .active_detail_subscribers
            .fetch_add(1, Ordering::Relaxed);
        if prev == 0 {
            self.detail_wake.notify_waiters();
        }
    }

    pub fn decrement_detail_subscribers(&self) {
        let mut cur = self.active_detail_subscribers.load(Ordering::Relaxed);
        while cur > 0 {
            match self.active_detail_subscribers.compare_exchange_weak(
                cur,
                cur - 1,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(next) => cur = next,
            }
        }
    }

    pub fn has_detail_subscribers(&self) -> bool {
        self.active_detail_subscribers.load(Ordering::Relaxed) > 0
    }

    pub fn has_dirty_db_changes(&self) -> bool {
        !self.dirty_upserts.is_empty()
            || !self.dirty_deletes.is_empty()
            || self.guardrails.has_dirty_cost()
    }

    pub fn mark_task_dirty(&self, id: &str) {
        let (lock, cvar) = &self.db_flush_gate;
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let was_clean = self.dirty_upserts.is_empty() && self.dirty_deletes.is_empty();
        self.dirty_deletes.remove(id);
        self.dirty_upserts.insert(id.to_string());
        if was_clean {
            cvar.notify_one();
        }
    }

    pub fn mark_task_deleted(&self, id: &str) {
        let (lock, cvar) = &self.db_flush_gate;
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let was_clean = self.dirty_upserts.is_empty() && self.dirty_deletes.is_empty();
        self.dirty_upserts.remove(id);
        self.dirty_deletes.insert(id.to_string());
        if was_clean {
            cvar.notify_one();
        }
    }

    /// Flush all dirty local tasks and deletes to SQLite in a single transaction.
    /// Zero disk I/O occurs when nothing changed; failed batches remain pending.
    pub fn flush_dirty_tasks(&self) -> usize {
        let (upsert_ids, delete_ids) = {
            let _guard = self
                .db_flush_gate
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !self.has_dirty_db_changes() {
                return 0;
            }
            let upsert_ids: Vec<String> =
                self.dirty_upserts.iter().map(|e| e.key().clone()).collect();
            let delete_ids: Vec<String> =
                self.dirty_deletes.iter().map(|e| e.key().clone()).collect();
            self.dirty_upserts.clear();
            self.dirty_deletes.clear();
            (upsert_ids, delete_ids)
        };

        let upserts: Vec<TaskItem> = upsert_ids
            .iter()
            .filter_map(|id| self.tasks.get(id).map(|t| t.value().clone()))
            .collect();
        let total = upserts.len() + delete_ids.len();
        let result = self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("SQLite mutex poisoned"))
            .and_then(|mut db| {
                if total > 0 {
                    db.save_tasks_batch(&upserts, &delete_ids)?;
                }
                self.guardrails.flush_cost_checkpoint(&db)
            });
        if let Err(e) = result {
            debug!("Batched SQLite task flush failed: {}", e);
            let (lock, cvar) = &self.db_flush_gate;
            let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            // A newer opposite operation wins over a failed batch's old marker.
            for id in upsert_ids {
                if !self.dirty_deletes.contains(&id) {
                    self.dirty_upserts.insert(id);
                }
            }
            for id in delete_ids {
                if !self.dirty_upserts.contains(&id) {
                    self.dirty_deletes.insert(id);
                }
            }
            cvar.notify_one();
            return 0;
        }
        total
    }

    pub fn record_audit(
        &self,
        actor: &str,
        action: &str,
        target: &str,
        allowed: bool,
        detail: &str,
    ) {
        if let Ok(db) = self.db.lock() {
            let _ = db.append_audit_log(now_ms(), actor, action, target, allowed, detail);
        }
    }

    pub fn current_pair_code(&self) -> String {
        self.pair_code
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn rotate_pair_code(&self) -> String {
        let next = uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
        let mut code = self.pair_code.write().unwrap_or_else(|e| e.into_inner());
        *code = next.clone();
        let result = self
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("SQLite mutex poisoned"))
            .and_then(|db| db.set_meta("pair_code", &next));
        if let Err(e) = result {
            debug!("Failed to persist rotated pairing code: {}", e);
        }
        next
    }

    pub fn pair_info(&self) -> PairInfo {
        let pair_code = self.current_pair_code();
        let host = if self.listen_host == "0.0.0.0" {
            self.node.hostname.clone()
        } else {
            self.listen_host.clone()
        };
        let listen_addr = format!("http://{host}:{}", self.listen_port);
        let pair_uri = format!(
            "lian-pair://{host}:{}?code={}&pubkey={}",
            self.listen_port, pair_code, self.public_key
        );
        PairInfo {
            node_id: self.node.node_id.clone(),
            hostname: self.node.hostname.clone(),
            public_key: self.public_key.clone(),
            pair_code,
            listen_addr,
            pair_uri,
        }
    }

    pub fn upsert_task(&self, task: TaskItem) {
        let _guard = self
            .task_mutation_gate
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        self.upsert_task_locked(task, true);
    }

    /// Collectors own live status/telemetry, not outcomes published independently via REST.
    /// Copy these fields at commit time, rather than from a potentially stale collector snapshot.
    pub fn upsert_collected_task(&self, mut task: TaskItem) {
        let _guard = self
            .task_mutation_gate
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = self.tasks.get(&task.id) {
            task.space_id = existing.space_id.clone();
            task.artifacts = existing.artifacts.clone();
            task.context_capsule_id = existing.context_capsule_id.clone();
            // Telemetry enrichment of an older hook must not resurrect a resolved prompt.
            if task.updated_at < existing.updated_at
                && task.decision.is_some()
                && existing.decision.is_none()
            {
                task.decision = None;
                task.status = existing.status;
                task.severity = existing.severity;
                task.badge = existing.badge.clone();
            }
        }
        self.upsert_task_locked(task, true);
    }

    /// Apply an outcome mutation to the latest task and commit atomically with other writers.
    pub fn mutate_task(
        &self,
        id: &str,
        mutation: impl FnOnce(Option<TaskItem>) -> Option<TaskItem>,
    ) -> Option<TaskItem> {
        let _guard = self
            .task_mutation_gate
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let current = self.tasks.get(id).map(|t| t.value().clone());
        let task = mutation(current)?;
        // Latest-task mutations own deliberate advisory promotion/removal.
        self.upsert_task_locked(task.clone(), false);
        Some(task)
    }

    fn upsert_task_locked(&self, mut task: TaskItem, preserve_pending: bool) {
        if task.node_id.is_empty() {
            task.node_id = self.node.node_id.clone();
        }

        // Automatic parent-child linking for local Claude Code / Codex sessions launched inside Orca.
        if task.parent_id.is_none() && task.node_id == self.node.node_id {
            if let Some(native_id) = task
                .id
                .strip_prefix("claude-code:")
                .or_else(|| task.id.strip_prefix("codex:"))
            {
                if let Some(parent) = self.orca_native_map.get(native_id) {
                    task.parent_id = Some(parent.value().clone());
                }
            }
        }

        if task.node_id == self.node.node_id {
            // Bare hook/emit updates own live status, not independently published outcomes or LCP links.
            if let Some(previous) = self.tasks.get(&task.id) {
                if task.space_id.is_none() {
                    task.space_id = previous.space_id.clone();
                }
                if task.context_capsule_id.is_none() {
                    task.context_capsule_id = previous.context_capsule_id.clone();
                }
                for key in [
                    "decision_resolution",
                    "decision_resolved_at",
                    "decision_focused_at",
                    "focused_at",
                    "bidirectional_approval",
                    "approval_expires_at",
                    "stopped_at",
                    "guardrail_pending",
                ] {
                    // Reconstructed snapshots retain the one advisory slot, unless
                    // an observer deliberately published a replacement guardrail.
                    if key == "guardrail_pending"
                        && (!preserve_pending
                            || task.decision.as_ref().is_some_and(|decision| {
                                decision.id.starts_with("guardrail:")
                                    && previous
                                        .decision
                                        .as_ref()
                                        .is_none_or(|old| old.id != decision.id)
                            }))
                    {
                        continue;
                    }
                    if task
                        .payload
                        .get("_meta")
                        .and_then(|meta| meta.get(key))
                        .is_some()
                    {
                        continue;
                    }
                    if let Some(resolution) =
                        previous.payload.get("_meta").and_then(|meta| meta.get(key))
                    {
                        if !task.payload.is_object() {
                            task.payload = serde_json::json!({});
                        }
                        if !task
                            .payload
                            .get("_meta")
                            .is_some_and(serde_json::Value::is_object)
                        {
                            task.payload["_meta"] = serde_json::json!({});
                        }
                        task.payload["_meta"][key] = resolution.clone();
                    }
                }
                // A collector update cannot silently clear an unresolved safety prompt.
                // Decision resolution mutates the latest task and adds a distinct resolution marker.
                // A live native permission owns the blocker until the registry resolves it.
                if let Some(prompt) = previous
                    .decision
                    .as_ref()
                    .filter(|d| self.approvals.contains(&d.id))
                {
                    task.decision = Some(prompt.clone());
                    task.status = previous.status;
                    task.severity = previous.severity;
                    task.badge = previous.badge.clone();
                }
                if task.decision.is_none()
                    && task.payload.pointer("/_meta/decision_resolution")
                        == previous.payload.pointer("/_meta/decision_resolution")
                    && task.payload.pointer("/_meta/decision_resolved_at")
                        == previous.payload.pointer("/_meta/decision_resolved_at")
                {
                    if let Some(alert) = previous
                        .decision
                        .as_ref()
                        .filter(|d| d.id.starts_with("guardrail:"))
                    {
                        task.decision = Some(alert.clone());
                    }
                }
                for artifact in &previous.artifacts {
                    if !task.artifacts.iter().any(|a| a.id == artifact.id) {
                        task.artifacts.push(artifact.clone());
                    }
                }
            }
            if task
                .payload
                .pointer("/_meta/guardrail_pending")
                .is_some_and(serde_json::Value::is_object)
            {
                if !task.tags.iter().any(|tag| tag == "guardrail:pending") {
                    task.tags.push("guardrail:pending".into());
                }
            } else {
                task.tags.retain(|tag| tag != "guardrail:pending");
            }
            self.spaces.apply_extractors(&mut task);
            if self.guardrails.evaluate_task(&mut task) {
                let _guard = self
                    .db_flush_gate
                    .0
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                self.db_flush_gate.1.notify_one();
            }
        }

        cap_task_artifacts(&mut task);
        if is_retained_outcome(&task) {
            self.retained_tasks.insert(task.id.clone(), task.updated_at);
        } else {
            self.retained_tasks.remove(&task.id);
        }
        let prev_status = self.tasks.get(&task.id).map(|p| p.status);
        let new_hash = task_semantic_hash(&task);
        let changed = match self.task_hashes.get(&task.id) {
            Some(prev_hash) => *prev_hash != new_hash,
            None => true,
        };

        if !changed {
            // Refresh volatile metadata in memory only — zero SQLite write/WS broadcast.
            // Replay IDs and hook timestamps intentionally do not affect the semantic hash.
            if let Some(mut entry) = self.tasks.get_mut(&task.id) {
                entry.updated_at = task.updated_at;
                entry.ttl_ms = task.ttl_ms;
                if task.raw.is_some() {
                    entry.raw = task.raw;
                }
                if let Some(meta) = task.payload.get("_meta") {
                    if !entry.payload.is_object() {
                        entry.payload = serde_json::json!({});
                    }
                    entry.payload["_meta"] = meta.clone();
                }
            }
            return;
        }

        self.task_hashes.insert(task.id.clone(), new_hash);
        self.tasks.insert(task.id.clone(), task.clone());

        // Trigger OS desktop notification when a task newly transitions into WaitingInput!
        if task.status == TaskStatus::WaitingInput && prev_status != Some(TaskStatus::WaitingInput)
        {
            notify::maybe_notify_waiting(self, &task);
        } else if task.node_id == self.node.node_id
            && task.source_id == "wrap"
            && matches!(task.status, TaskStatus::Succeeded | TaskStatus::Failed)
            && prev_status != Some(task.status)
        {
            notify::maybe_notify_completion(self, &task);
        }

        if task.node_id == self.node.node_id && task.source_id != "sysinfo" {
            self.mark_task_dirty(&task.id);
        }
        self.broadcast(WsServerFrame::TaskUpsert { task });
        // At most 500 historical outcomes even between sweeps; active/pinned tasks are exempt.
        while self.retained_tasks.len() > MAX_RETAINED_OUTCOMES {
            let oldest = self
                .retained_tasks
                .iter()
                .min_by(|a, b| a.value().cmp(b.value()).then_with(|| b.key().cmp(a.key())))
                .map(|e| e.key().clone());
            if let Some(id) = oldest {
                self.remove_task_locked(&id);
            } else {
                break;
            }
        }
    }

    pub fn remove_task(&self, id: &str) -> bool {
        let _guard = self
            .task_mutation_gate
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        self.remove_task_locked(id)
    }

    fn remove_task_locked(&self, id: &str) -> bool {
        let removed = self.tasks.remove(id);
        if let Some((_, task)) = &removed {
            if let Some(decision) = &task.decision {
                self.approvals.resolve(
                    &decision.id,
                    crate::approvals::ApprovalVerdict::FallbackTerminal,
                );
            }
        }
        let removed = removed.is_some();
        self.task_hashes.remove(id);
        self.retained_tasks.remove(id);
        self.muted_tasks.remove(id);
        self.last_notified.remove(id);
        let native = id
            .strip_prefix("claude-code:")
            .or_else(|| id.strip_prefix("codex:"));
        self.orca_native_map
            .retain(|key, parent| parent != id && native != Some(key.as_str()));
        self.guardrails.remove_task(id);
        if removed {
            self.mark_task_deleted(id);
            self.broadcast(WsServerFrame::TaskRemove { id: id.to_string() });
        }
        removed
    }

    /// Atomically check ownership before removing a peer task; never remove local/other-peer state.
    pub fn remove_remote_task(&self, id: &str, node_id: &str) -> bool {
        let _guard = self
            .task_mutation_gate
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if node_id == self.node.node_id
            || !self
                .tasks
                .get(id)
                .is_some_and(|entry| entry.node_id == node_id)
        {
            return false;
        }
        self.remove_task_locked(id)
    }

    /// Remote writers cannot take over an existing task owned by this daemon or another peer.
    pub fn upsert_remote_task(&self, task: TaskItem, expected_node_id: &str) -> bool {
        let _guard = self
            .task_mutation_gate
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if expected_node_id.is_empty()
            || expected_node_id == self.node.node_id
            || task.node_id != expected_node_id
            || self
                .tasks
                .get(&task.id)
                .is_some_and(|entry| entry.node_id != expected_node_id)
        {
            return false;
        }
        self.upsert_task_locked(task, false);
        true
    }

    /// Link an Orca session to a native Claude/Codex session ID and retroactively patch existing tasks.
    pub fn register_orca_link(&self, native_id: &str, orca_task_id: &str) {
        self.orca_native_map
            .insert(native_id.to_string(), orca_task_id.to_string());

        for prefix in ["claude-code:", "codex:"] {
            let child_id = format!("{prefix}{native_id}");
            if let Some(mut entry) = self.tasks.get_mut(&child_id) {
                if entry.parent_id.as_deref() != Some(orca_task_id) {
                    entry.parent_id = Some(orca_task_id.to_string());
                    let updated = entry.clone();
                    drop(entry);
                    let hash = task_semantic_hash(&updated);
                    self.task_hashes.insert(updated.id.clone(), hash);
                    self.mark_task_dirty(&updated.id);
                    self.broadcast(WsServerFrame::TaskUpsert { task: updated });
                }
            }
        }
    }

    pub fn snapshot_tasks(&self) -> Vec<TaskItem> {
        let mut items: Vec<TaskItem> = self.tasks.iter().map(|e| e.value().clone()).collect();
        items.sort_unstable_by(|a, b| {
            status_rank(a.status)
                .cmp(&status_rank(b.status))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
                .then_with(|| a.id.cmp(&b.id))
        });
        items
    }

    pub fn snapshot_local_tasks(&self) -> Vec<TaskItem> {
        let mut items: Vec<TaskItem> = self
            .tasks
            .iter()
            .filter(|e| e.value().node_id == self.node.node_id)
            .map(|e| e.value().clone())
            .collect();
        items.sort_unstable_by(|a, b| {
            status_rank(a.status)
                .cmp(&status_rank(b.status))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
                .then_with(|| a.id.cmp(&b.id))
        });
        items
    }

    pub fn snapshot_boards(&self) -> Vec<BoardConfig> {
        let mut items: Vec<BoardConfig> = self.boards.iter().map(|e| e.value().clone()).collect();
        items.sort_unstable_by(|a, b| {
            board_rank(&a.id)
                .cmp(&board_rank(&b.id))
                .then_with(|| a.id.cmp(&b.id))
        });
        items
    }

    pub fn snapshot_sources(&self) -> Vec<SourceConfig> {
        let mut items: Vec<SourceConfig> = self.sources.iter().map(|e| e.value().clone()).collect();
        items.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        items
    }

    pub fn snapshot_nodes(&self) -> Vec<NodeInfo> {
        let mut out = vec![self.node.clone()];
        let mut remotes: Vec<NodeInfo> = self
            .remote_nodes
            .iter()
            .map(|e| e.value().clone())
            .collect();
        remotes.sort_by(|a, b| a.hostname.cmp(&b.hostname));
        out.extend(remotes);
        out
    }

    pub fn snapshot_peers(&self) -> Vec<PeerConfig> {
        let mut out: Vec<PeerConfig> = self.peers.iter().map(|e| e.value().clone()).collect();
        out.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        out
    }

    pub fn save_board(&self, board: BoardConfig) -> anyhow::Result<()> {
        let now = now_ms();
        if let Ok(db) = self.db.lock() {
            db.save_board(&board, now)?;
        }
        self.boards.insert(board.id.clone(), board.clone());
        self.cloud.mark_board_dirty(&board.id);
        self.broadcast(WsServerFrame::BoardUpdated { board });
        Ok(())
    }

    pub fn save_source(&self, source: SourceConfig) -> anyhow::Result<()> {
        let now = now_ms();
        if let Ok(db) = self.db.lock() {
            db.save_source(&source, now)?;
        }
        self.sources.insert(source.id.clone(), source.clone());
        self.broadcast(WsServerFrame::SourceUpdated { source });
        Ok(())
    }

    pub fn save_peer_metadata_only(&self, peer: PeerConfig) -> anyhow::Result<()> {
        let now = now_ms();
        if let Ok(db) = self.db.lock() {
            db.save_peer(&peer, now)?;
        }
        self.peers.insert(peer.id.clone(), peer);
        self.broadcast_nodes();
        Ok(())
    }

    pub fn save_trusted_peer(&self, tp: TrustedPeer) -> anyhow::Result<()> {
        let now = now_ms();
        if let Ok(db) = self.db.lock() {
            db.save_trusted_peer(&tp, now)?;
        }
        self.trusted_peers.insert(tp.node_id.clone(), tp);
        Ok(())
    }

    pub fn register_peer_ws(&self, peer_node_id: &str) -> CancelToken {
        let token = CancelToken::new();
        self.peer_ws_tokens
            .entry(peer_node_id.to_string())
            .or_default()
            .push(token.clone());
        token
    }

    pub fn disconnect_trusted_peer(&self, peer_node_id: &str) {
        if let Some((_, tokens)) = self.peer_ws_tokens.remove(peer_node_id) {
            for token in tokens {
                token.cancel();
            }
        }
    }

    pub fn prune_cancelled_peer_ws(&self, peer_node_id: &str) {
        let mut is_empty = false;
        if let Some(mut entry) = self.peer_ws_tokens.get_mut(peer_node_id) {
            entry.retain(|t| !t.is_cancelled());
            is_empty = entry.is_empty();
        }
        if is_empty {
            self.peer_ws_tokens
                .remove_if(peer_node_id, |_, v| v.is_empty());
        }
    }

    pub fn broadcast_nodes(&self) {
        self.broadcast(WsServerFrame::NodesUpdated {
            nodes: self.snapshot_nodes(),
            peers: self.snapshot_peers(),
        });
    }

    pub async fn forward_remote_action(
        &self,
        remote_node_id: &str,
        task_id: &str,
        action_id: &str,
    ) -> ActionResult {
        mesh::forward_action(self, remote_node_id, task_id, action_id).await
    }

    pub fn reap_expired_tasks(&self) {
        let _guard = self
            .task_mutation_gate
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let now = now_ms();
        let expired: Vec<String> = self
            .tasks
            .iter()
            .filter_map(|entry| {
                let task = entry.value();
                if is_retained_outcome(task)
                    && now.saturating_sub(task.updated_at) > OUTCOME_RETENTION_MS
                {
                    return Some(task.id.clone());
                }
                if task.node_id != self.node.node_id {
                    return None;
                }
                if let Some(ttl) = task.ttl_ms {
                    if now.saturating_sub(task.updated_at) > ttl as i64 {
                        return Some(task.id.clone());
                    }
                }
                None
            })
            .collect();

        for id in expired {
            self.remove_task_locked(&id);
        }
        let last = self.last_retention_sweep.load(Ordering::Relaxed);
        if now.saturating_sub(last) >= 60_000 {
            self.last_retention_sweep.store(now, Ordering::Relaxed);
            if let Ok(db) = self.db.lock() {
                if let Err(error) = db.prune_tasks(now) {
                    tracing::warn!("Task retention failed: {error}");
                }
            }
        }
    }
}

fn status_rank(s: TaskStatus) -> u8 {
    match s {
        TaskStatus::WaitingInput => 0,
        TaskStatus::Failed => 1,
        TaskStatus::Running => 2,
        TaskStatus::Idle => 3,
        TaskStatus::Succeeded => 4,
        TaskStatus::Unknown => 5,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Duration;

    #[tokio::test(flavor = "current_thread")]
    async fn queued_advisories_survive_snapshots_but_not_deliberate_removal() {
        use crate::spaces::tests::{TestState, TEST_ENV};
        let _env = TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let fixture = TestState::new();
        let state = &fixture.state;
        let task: TaskItem = serde_json::from_value(json!({
            "id": "claude-code:queued", "node_id": state.node.node_id,
            "source_id": "claude-code", "kind": "agent.session", "title": "Queued advisory",
            "status": "waiting_input", "severity": "attention", "badge": "permission", "summary": "",
            "updated_at": now_ms(), "telemetry": {"tool_count": 61},
            "decision": {"id": "perm:queued", "question": "Approve?", "evidence": "",
                "options": [], "blocking_count": 1, "created_at": now_ms()}
        })).unwrap();
        let (_receiver, guard) = state
            .approvals
            .register(
                "perm:queued".into(),
                task.id.clone(),
                Duration::from_secs(60),
            )
            .unwrap();
        state.upsert_task(task.clone());
        let pending = state
            .tasks
            .get(&task.id)
            .unwrap()
            .payload
            .pointer("/_meta/guardrail_pending")
            .unwrap()
            .clone();
        let hash = *state.task_hashes.get(&task.id).unwrap();
        let mut snapshot = task.clone();
        snapshot.decision = None;
        snapshot.status = TaskStatus::Running;
        state.upsert_collected_task(snapshot.clone());
        state.upsert_task(snapshot.clone());
        {
            let saved = state.tasks.get(&task.id).unwrap();
            assert_eq!(saved.decision.as_ref().unwrap().id, "perm:queued");
            assert_eq!(
                saved.payload.pointer("/_meta/guardrail_pending"),
                Some(&pending)
            );
            assert_eq!(
                saved
                    .tags
                    .iter()
                    .filter(|tag| *tag == "guardrail:pending")
                    .count(),
                1
            );
            assert_eq!(*state.task_hashes.get(&task.id).unwrap(), hash);
        }
        state.mutate_task(&task.id, |current| {
            let mut current = current?;
            current.payload["_meta"]
                .as_object_mut()?
                .remove("guardrail_pending");
            Some(current)
        });
        {
            let saved = state.tasks.get(&task.id).unwrap();
            assert!(saved.payload.pointer("/_meta/guardrail_pending").is_none());
            assert!(!saved.tags.iter().any(|tag| tag == "guardrail:pending"));
        }
        state.mutate_task(&task.id, |current| {
            let mut current = current?;
            current.payload["_meta"]["guardrail_pending"] = pending;
            Some(current)
        });
        drop(guard);
        state.mutate_task(&task.id, |current| {
            let mut current = current?;
            current.decision = None;
            current.status = TaskStatus::Running;
            current.payload["_meta"]["decision_resolution"] = json!("approved");
            current.payload["_meta"]["decision_resolved_at"] = json!(now_ms());
            Some(current)
        });
        {
            let saved = state.tasks.get(&task.id).unwrap();
            assert_eq!(
                saved.decision.as_ref().unwrap().id,
                "guardrail:tool_bloat:claude-code:queued"
            );
            assert!(saved.payload.pointer("/_meta/guardrail_pending").is_none());
            assert!(!saved.tags.iter().any(|tag| tag == "guardrail:pending"));
        }
        state.mutate_task(&task.id, |current| {
            let mut current = current?;
            current.decision = None;
            current.payload["_meta"]["decision_resolution"] = json!("dismissed");
            Some(current)
        });
        state.upsert_collected_task(snapshot);
        let saved = state.tasks.get(&task.id).unwrap();
        assert!(saved.decision.is_none());
        assert!(saved.payload.pointer("/_meta/guardrail_pending").is_none());
    }

    #[test]
    fn retention_bounds_outcomes_artifacts_and_cleans_auxiliary_maps() {
        use crate::spaces::tests::{TestState, TEST_ENV};
        let _env = TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let fixture = TestState::new();
        let state = &fixture.state;
        let now = now_ms();
        let mut task: TaskItem = serde_json::from_value(json!({
            "id": "age-old", "node_id": state.node.node_id, "source_id": "smoke", "kind": "custom",
            "title": "Retained outcome", "status": "idle", "severity": "info", "badge": "idle", "summary": "",
            "updated_at": now - OUTCOME_RETENTION_MS - 1
        })).unwrap();
        state.upsert_task(task.clone());
        state.reap_expired_tasks();
        assert!(state.tasks.is_empty());
        task.updated_at = now;
        task.id = "pinned".into();
        task.tags.push("pinned".into());
        state.upsert_task(task.clone());
        task.tags.clear();
        for i in 0..510 {
            task.id = format!("outcome-{i:04}");
            task.updated_at = now + i;
            state.upsert_task(task.clone());
        }
        assert_eq!(state.retained_tasks.len(), 500);
        assert_eq!(state.tasks.len(), 501);
        assert!(state.tasks.contains_key("pinned"));
        state.flush_dirty_tasks();
        assert_eq!(state.db.lock().unwrap().load_tasks().unwrap().len(), 501);
        task.id = "claude-code:native".into();
        task.status = TaskStatus::Running;
        task.artifacts = (0..40)
            .map(|i| {
                serde_json::from_value(json!({
            "id": format!("artifact-{i}"), "task_id": task.id, "kind": "file", "title": "Proof",
            "created_at": i, "inferred": i < 8, "archived": i < 8
        })).unwrap()
            })
            .collect();
        state.upsert_task(task.clone());
        let saved = state.tasks.get(&task.id).unwrap();
        assert_eq!(saved.artifacts.len(), 32);
        assert!(saved.artifacts.iter().all(|a| !a.archived && !a.inferred));
        drop(saved);
        state
            .orca_native_map
            .insert("native".into(), "orca:parent".into());
        state.muted_tasks.insert(task.id.clone());
        state.last_notified.insert(task.id.clone(), now);
        assert!(state.remove_task(&task.id));
        assert!(!state.task_hashes.contains_key(&task.id));
        assert!(
            !state.muted_tasks.contains(&task.id) && !state.last_notified.contains_key(&task.id)
        );
        assert!(state.orca_native_map.is_empty());
        state
            .orca_native_map
            .insert("child-a".into(), "orca:parent".into());
        state
            .orca_native_map
            .insert("child-b".into(), "orca:parent".into());
        state.remove_task("orca:parent");
        assert!(state.orca_native_map.is_empty());
        assert!(!state.remove_remote_task("pinned", &state.node.node_id));
        let remote = TaskItem {
            id: "peer:task".into(),
            node_id: "peer-a".into(),
            artifacts: vec![],
            ..task.clone()
        };
        assert!(state.upsert_remote_task(remote.clone(), "peer-a"));
        assert!(!state.remove_remote_task(&remote.id, "peer-b"));
        assert!(!state.upsert_remote_task(
            TaskItem {
                node_id: "peer-b".into(),
                ..remote.clone()
            },
            "peer-b"
        ));
        assert!(!state.upsert_remote_task(
            TaskItem {
                id: "pinned".into(),
                ..remote.clone()
            },
            "peer-a"
        ));
        state.muted_tasks.insert(remote.id.clone());
        assert!(state.remove_remote_task(&remote.id, "peer-a"));
        assert!(!state.tasks.contains_key(&remote.id) && !state.muted_tasks.contains(&remote.id));
        let active: Vec<_> = (0..1100)
            .map(|i| TaskItem {
                id: format!("active-{i:04}"),
                artifacts: vec![],
                updated_at: now + 1000,
                ..task.clone()
            })
            .collect();
        state
            .db
            .lock()
            .unwrap()
            .save_tasks_batch(&active, &[])
            .unwrap();
        assert_eq!(state.db.lock().unwrap().load_tasks().unwrap().len(), 1000);
    }

    #[test]
    fn outcome_hash_and_tiers_keep_stable_idle_semantics() {
        let mut task: TaskItem = serde_json::from_value(json!({
            "id": "sample", "node_id": "local", "source_id": "sample", "kind": "custom",
            "title": "Sample", "status": "running", "severity": "info", "badge": "working",
            "summary": "", "updated_at": 1, "raw": "log", "payload": {"value": 1},
            "space_id": "demo", "telemetry": {"model": "claude-sonnet-4", "cost_usd": 0.1234},
            "decision": {"id": "d", "question": "Continue?", "created_at": 1},
            "artifacts": [{"id": "a", "task_id": "sample", "kind": "file", "title": "Output", "created_at": 1}]
        })).unwrap();
        let initial = task_semantic_hash(&task);
        task.updated_at = 200;
        task.telemetry.as_mut().unwrap().cost_usd = Some(0.12340001);
        task.decision.as_mut().unwrap().created_at = 200;
        assert_eq!(initial, task_semantic_hash(&task));
        task.artifacts[0].archived = true;
        assert_ne!(initial, task_semantic_hash(&task));
        let badge = strip_task_for_tier(&task, WsTier::Badge);
        assert!(badge.raw.is_none() && badge.payload.is_null());
        assert_eq!(badge.artifacts, task.artifacts);
        assert_eq!(badge.decision, task.decision);
        assert_eq!(badge.telemetry, task.telemetry);
        assert_eq!(badge.space_id, task.space_id);
        let compact = strip_task_for_tier(&task, WsTier::Compact);
        assert!(compact.raw.is_none());
        assert_eq!(compact.payload, task.payload);
        assert_eq!(strip_task_for_tier(&task, WsTier::Detail), task);
    }
}

fn board_rank(id: &str) -> u8 {
    match id {
        "agents" => 0,
        "overview" => 1,
        "infra" => 2,
        _ => 10,
    }
}
