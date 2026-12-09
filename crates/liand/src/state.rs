use std::sync::{Arc, Mutex};

use dashmap::{DashMap, DashSet};
use ed25519_dalek::SigningKey;
use lian_core::{
    default_boards, default_sources, now_ms, ActionResult, BoardConfig, NodeInfo, PairInfo,
    PeerConfig, PeerPermission, SourceConfig, TaskItem, TaskStatus, TrustedPeer, WsServerFrame,
};
use tokio::sync::{broadcast, mpsc, oneshot, Notify};
use tracing::debug;

use crate::cloud::CloudBridge;
use crate::db::Db;
use crate::mesh;
use crate::notify;
use crate::plugins::PluginManager;

pub struct AppState {
    pub node: NodeInfo,
    pub token: String,
    pub signing_key: SigningKey,
    pub public_key: String,
    pub pair_code: String,
    pub listen_host: String,
    pub listen_port: u16,
    pub started_at: i64,
    pub tasks: DashMap<String, TaskItem>,
    pub boards: DashMap<String, BoardConfig>,
    pub sources: DashMap<String, SourceConfig>,
    /// Maps native Claude/Codex session ID -> parent Orca task ID (`orca:<session_id>`).
    pub orca_native_map: DashMap<String, String>,
    /// Alert mute set + last notification timestamps.
    pub muted_tasks: DashSet<String>,
    pub last_notified: DashMap<String, i64>,
    /// L1 + L2 Plugin Manager.
    pub plugins: PluginManager,
    /// Multi-machine Mesh state (M3).
    pub peers: DashMap<String, PeerConfig>,
    pub trusted_peers: DashMap<String, TrustedPeer>,
    pub remote_nodes: DashMap<String, NodeInfo>,
    pub remote_boards: DashMap<String, Vec<BoardConfig>>,
    pub peer_senders: DashMap<String, mpsc::Sender<lian_core::PeerWireFrame>>,
    pub peer_tasks: DashMap<String, tokio::task::AbortHandle>,
    pub pending_remote_actions: DashMap<String, oneshot::Sender<(bool, String)>>,
    /// Supabase Cloud Sync Bridge (M4).
    pub cloud: CloudBridge,
    pub db: Arc<Mutex<Db>>,
    pub tx: broadcast::Sender<WsServerFrame>,
    pub shutdown: Arc<Notify>,
}

impl AppState {
    pub fn init(db: Db, listen_host: String, listen_port: u16) -> anyhow::Result<Arc<Self>> {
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
        let (signing_key, public_key) = mesh::load_or_create_signing_key(&db)?;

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

        let cloud = CloudBridge::load(&db);
        let (tx, _) = broadcast::channel(512);

        Ok(Arc::new(Self {
            node,
            token,
            signing_key,
            public_key,
            pair_code,
            listen_host,
            listen_port,
            started_at: now_ms(),
            tasks: DashMap::new(),
            boards,
            sources,
            orca_native_map: DashMap::new(),
            muted_tasks: DashSet::new(),
            last_notified: DashMap::new(),
            plugins,
            peers,
            trusted_peers,
            remote_nodes: DashMap::new(),
            remote_boards: DashMap::new(),
            peer_senders: DashMap::new(),
            peer_tasks: DashMap::new(),
            pending_remote_actions: DashMap::new(),
            cloud,
            db: Arc::new(Mutex::new(db)),
            tx,
            shutdown: Arc::new(Notify::new()),
        }))
    }

    pub fn pair_info(&self) -> PairInfo {
        let host = if self.listen_host == "0.0.0.0" {
            self.node.hostname.clone()
        } else {
            self.listen_host.clone()
        };
        let listen_addr = format!("http://{host}:{}", self.listen_port);
        let pair_uri = format!(
            "lian-pair://{host}:{}?code={}&pubkey={}",
            self.listen_port, self.pair_code, self.public_key
        );
        PairInfo {
            node_id: self.node.node_id.clone(),
            hostname: self.node.hostname.clone(),
            public_key: self.public_key.clone(),
            pair_code: self.pair_code.clone(),
            listen_addr,
            pair_uri,
        }
    }

    pub fn upsert_task(&self, mut task: TaskItem) {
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

        let prev_status = self.tasks.get(&task.id).map(|p| p.status);
        let changed = match self.tasks.get(&task.id) {
            Some(prev) => {
                prev.status != task.status
                    || prev.severity != task.severity
                    || prev.title != task.title
                    || prev.badge != task.badge
                    || prev.summary != task.summary
                    || prev.parent_id != task.parent_id
                    || prev.metrics != task.metrics
                    || prev.payload != task.payload
                    || prev.progress != task.progress
                    || prev.tags != task.tags
            }
            None => true,
        };

        self.tasks.insert(task.id.clone(), task.clone());

        // Trigger OS desktop notification when a task newly transitions into WaitingInput!
        if task.status == TaskStatus::WaitingInput && prev_status != Some(TaskStatus::WaitingInput) {
            notify::maybe_notify_waiting(self, &task);
        }

        if changed {
            if task.node_id == self.node.node_id {
                if let Ok(db) = self.db.lock() {
                    if let Err(e) = db.save_task(&task) {
                        debug!("Failed to persist task {}: {}", task.id, e);
                    }
                }
            }
            let _ = self.tx.send(WsServerFrame::TaskUpsert { task });
        }
    }

    pub fn remove_task(&self, id: &str) -> bool {
        let removed = self.tasks.remove(id).is_some();
        if removed {
            if let Ok(db) = self.db.lock() {
                let _ = db.delete_task(id);
            }
            let _ = self.tx.send(WsServerFrame::TaskRemove { id: id.to_string() });
        }
        removed
    }

    pub fn clear_remote_node_tasks(&self, remote_node_id: &str) {
        let ids: Vec<String> = self
            .tasks
            .iter()
            .filter(|e| e.value().node_id == remote_node_id)
            .map(|e| e.key().clone())
            .collect();
        for id in ids {
            if self.tasks.remove(&id).is_some() {
                let _ = self.tx.send(WsServerFrame::TaskRemove { id });
            }
        }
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
                    let _ = self.tx.send(WsServerFrame::TaskUpsert { task: updated });
                }
            }
        }
    }

    pub fn snapshot_tasks(&self) -> Vec<TaskItem> {
        let mut items: Vec<TaskItem> = self.tasks.iter().map(|e| e.value().clone()).collect();
        items.sort_by(|a, b| {
            status_rank(a.status)
                .cmp(&status_rank(b.status))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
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
        items.sort_by(|a, b| {
            status_rank(a.status)
                .cmp(&status_rank(b.status))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        items
    }

    pub fn snapshot_boards(&self) -> Vec<BoardConfig> {
        let mut items: Vec<BoardConfig> = self.boards.iter().map(|e| e.value().clone()).collect();
        items.sort_by(|a, b| {
            board_rank(&a.id)
                .cmp(&board_rank(&b.id))
                .then_with(|| a.id.cmp(&b.id))
        });
        items
    }

    pub fn snapshot_sources(&self) -> Vec<SourceConfig> {
        let mut items: Vec<SourceConfig> = self.sources.iter().map(|e| e.value().clone()).collect();
        items.sort_by(|a, b| a.id.cmp(&b.id));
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
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    pub fn save_board(&self, board: BoardConfig) -> anyhow::Result<()> {
        let now = now_ms();
        if let Ok(db) = self.db.lock() {
            db.save_board(&board, now)?;
        }
        self.boards.insert(board.id.clone(), board.clone());
        let _ = self.tx.send(WsServerFrame::BoardUpdated { board });
        Ok(())
    }

    pub fn save_source(&self, source: SourceConfig) -> anyhow::Result<()> {
        let now = now_ms();
        if let Ok(db) = self.db.lock() {
            db.save_source(&source, now)?;
        }
        self.sources.insert(source.id.clone(), source.clone());
        let _ = self.tx.send(WsServerFrame::SourceUpdated { source });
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

    pub fn broadcast_nodes(&self) {
        let _ = self.tx.send(WsServerFrame::NodesUpdated {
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
        let now = now_ms();
        let expired: Vec<String> = self
            .tasks
            .iter()
            .filter_map(|entry| {
                let task = entry.value();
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
            self.remove_task(&id);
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

fn board_rank(id: &str) -> u8 {
    match id {
        "agents" => 0,
        "overview" => 1,
        "infra" => 2,
        _ => 10,
    }
}
