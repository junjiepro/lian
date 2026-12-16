use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use anyhow::{Context, Result};
use dashmap::DashMap;
use lian_core::{
    now_ms, plugins_dir, EmitTaskRequest, PluginInfo, PluginKind, PluginManifest, TaskAction,
    TaskItem, TaskStatus, WsServerFrame,
};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use crate::collectors;
use crate::state::{AppState, CancelToken};

const STDERR_RING_CAP: usize = 4096;

struct StderrRing {
    buf: VecDeque<u8>,
}

impl StderrRing {
    fn new() -> Self {
        Self {
            buf: VecDeque::with_capacity(STDERR_RING_CAP),
        }
    }

    fn push_bytes(&mut self, data: &[u8]) {
        if data.len() >= STDERR_RING_CAP {
            self.buf.clear();
            self.buf.extend(&data[data.len() - STDERR_RING_CAP..]);
            return;
        }
        let overflow = (self.buf.len() + data.len()).saturating_sub(STDERR_RING_CAP);
        if overflow > 0 {
            self.buf.drain(..overflow);
        }
        self.buf.extend(data);
    }

    fn tail_summary(&self) -> Option<String> {
        if self.buf.is_empty() {
            return None;
        }
        let bytes: Vec<u8> = self.buf.iter().copied().collect();
        let text = String::from_utf8_lossy(&bytes);
        text.lines()
            .rev()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .map(|l| l.chars().take(200).collect())
    }
}

struct InstalledPlugin {
    manifest: PluginManifest,
    path: PathBuf,
    running: bool,
    last_error: Option<String>,
}

struct RpcHandle {
    tx: mpsc::Sender<String>,
    cancel: CancelToken,
    abort: tokio::task::AbortHandle,
}

pub struct PluginManager {
    installed: DashMap<String, InstalledPlugin>,
    rpc_handles: DashMap<String, RpcHandle>,
    rpc_seq: AtomicU64,
}

impl PluginManager {
    pub fn new() -> Self {
        Self {
            installed: DashMap::new(),
            rpc_handles: DashMap::new(),
            rpc_seq: AtomicU64::new(1),
        }
    }

    /// Scan user/env, executable-adjacent, prefix/share/lian and CWD plugin directories.
    pub fn scan_manifests(&self) -> Vec<(PluginManifest, PathBuf)> {
        let mut dirs_to_scan = vec![plugins_dir()];
        if let Ok(custom) = std::env::var("LIAN_BUILTIN_PLUGINS_DIR") {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                dirs_to_scan.push(PathBuf::from(trimmed));
            }
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(exe_dir) = exe.parent() {
                dirs_to_scan.push(exe_dir.join("plugins"));
                if let Some(prefix) = exe_dir.parent() {
                    dirs_to_scan.push(prefix.join("share/lian/plugins"));
                }
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            dirs_to_scan.push(cwd.join("plugins"));
        }

        let mut found = Vec::new();
        for dir in dirs_to_scan {
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().and_then(|e| e.to_str()) == Some("toml") {
                        match std::fs::read_to_string(&path).and_then(|txt| {
                            toml::from_str::<PluginManifest>(&txt).map_err(|e| {
                                std::io::Error::new(std::io::ErrorKind::InvalidData, e)
                            })
                        }) {
                            Ok(manifest) => {
                                if !self.installed.contains_key(&manifest.id) {
                                    self.installed.insert(
                                        manifest.id.clone(),
                                        InstalledPlugin {
                                            manifest: manifest.clone(),
                                            path: path.clone(),
                                            running: false,
                                            last_error: None,
                                        },
                                    );
                                    found.push((manifest, path));
                                }
                            }
                            Err(e) => warn!("Skipping invalid plugin {:?}: {}", path, e),
                        }
                    }
                }
            }
        }
        found
    }

    pub fn sync_enabled_from_sources(&self, sources: &[lian_core::SourceConfig]) {
        for src in sources {
            if let Some(mut entry) = self.installed.get_mut(&src.id) {
                entry.manifest.enabled = src.enabled;
            }
        }
    }

    pub fn list_plugins(&self) -> Vec<PluginInfo> {
        let mut out: Vec<PluginInfo> = self
            .installed
            .iter()
            .map(|e| {
                let p = e.value();
                PluginInfo {
                    id: p.manifest.id.clone(),
                    name: p.manifest.name.clone(),
                    version: p.manifest.version.clone(),
                    kind: p.manifest.plugin_kind(),
                    enabled: p.manifest.enabled,
                    running: p.running,
                    description: p.manifest.description.clone(),
                    command: p.manifest.command.clone(),
                    path: Some(p.path.to_string_lossy().into_owned()),
                    last_error: p.last_error.clone(),
                }
            })
            .collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    pub fn start_enabled_rpc_plugins(&self, state: &Arc<AppState>) {
        let ids: Vec<String> = self
            .installed
            .iter()
            .filter(|e| {
                e.value().manifest.enabled
                    && e.value().manifest.plugin_kind() == PluginKind::StdioRpc
            })
            .map(|e| e.key().clone())
            .collect();

        for id in ids {
            self.spawn_rpc_plugin(Arc::clone(state), &id);
        }
    }

    pub fn install_from_toml(
        &self,
        state: &Arc<AppState>,
        toml_content: &str,
    ) -> Result<PluginInfo> {
        let manifest: PluginManifest =
            toml::from_str(toml_content).context("Invalid plugin TOML manifest")?;
        if manifest.id.trim().is_empty() {
            anyhow::bail!("Plugin manifest missing `id`");
        }

        let dir = plugins_dir();
        std::fs::create_dir_all(&dir)?;
        let safe_name = manifest
            .id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect::<String>();
        let path = dir.join(format!("{safe_name}.toml"));
        std::fs::write(&path, toml_content)?;

        // Stop previous instance if re-installing (both L2 RPC and L1 CLI loops)
        self.stop_rpc_plugin(&manifest.id);
        collectors::cancel_source(state, &manifest.id);

        self.installed.insert(
            manifest.id.clone(),
            InstalledPlugin {
                manifest: manifest.clone(),
                path: path.clone(),
                running: false,
                last_error: None,
            },
        );

        let src = manifest.to_source_config();
        let _ = state.save_source(src.clone());

        if manifest.enabled {
            match manifest.plugin_kind() {
                PluginKind::DeclarativeCli => {
                    collectors::spawn_cli_source(Arc::clone(state), src);
                }
                PluginKind::StdioRpc => {
                    self.spawn_rpc_plugin(Arc::clone(state), &manifest.id);
                }
            }
        }

        self.broadcast_plugins(state);
        self.list_plugins()
            .into_iter()
            .find(|p| p.id == manifest.id)
            .context("Installed plugin not found")
    }

    pub fn set_enabled(
        &self,
        state: &Arc<AppState>,
        plugin_id: &str,
        enabled: bool,
    ) -> Result<PluginInfo> {
        let (kind, src) = {
            let mut entry = self
                .installed
                .get_mut(plugin_id)
                .with_context(|| format!("Plugin `{plugin_id}` not found"))?;
            entry.manifest.enabled = enabled;
            // Persist enabled flag back to TOML only for user-installed plugins in ~/.lian/plugins
            if entry.path.starts_with(plugins_dir()) {
                if let Ok(serialized) = toml::to_string_pretty(&entry.manifest) {
                    let _ = std::fs::write(&entry.path, serialized);
                }
            }
            (
                entry.manifest.plugin_kind(),
                entry.manifest.to_source_config(),
            )
        };

        let _ = state.save_source(src.clone());

        match (kind, enabled) {
            (PluginKind::StdioRpc, true) => {
                self.spawn_rpc_plugin(Arc::clone(state), plugin_id);
            }
            (PluginKind::StdioRpc, false) => {
                self.stop_rpc_plugin(plugin_id);
            }
            (PluginKind::DeclarativeCli, true) => {
                collectors::spawn_cli_source(Arc::clone(state), src);
            }
            (PluginKind::DeclarativeCli, false) => {
                collectors::cancel_source(state, plugin_id);
            }
        }

        self.broadcast_plugins(state);
        self.list_plugins()
            .into_iter()
            .find(|p| p.id == plugin_id)
            .context("Plugin missing")
    }

    pub fn remove_plugin(&self, state: &Arc<AppState>, plugin_id: &str) -> Result<bool> {
        self.stop_rpc_plugin(plugin_id);
        collectors::cancel_source(state, plugin_id);
        let removed = self.installed.remove(plugin_id);
        if let Some((_, plugin)) = removed {
            // Only remove files inside user `~/.lian/plugins` (avoid deleting repo built-ins unexpectedly)
            if plugin.path.starts_with(plugins_dir()) {
                let _ = std::fs::remove_file(&plugin.path);
            }
            state.sources.remove(plugin_id);
            if let Ok(db) = state.db.lock() {
                let _ = db.delete_source(plugin_id);
            }
            self.broadcast_plugins(state);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub fn stop_rpc_plugin(&self, plugin_id: &str) {
        if let Some((_, handle)) = self.rpc_handles.remove(plugin_id) {
            handle.cancel.cancel();
            handle.abort.abort();
        }
        if let Some(mut p) = self.installed.get_mut(plugin_id) {
            p.running = false;
        }
    }

    pub async fn send_refresh(&self, plugin_id: &str) -> bool {
        let tx = match self.rpc_handles.get(plugin_id) {
            Some(h) => h.tx.clone(),
            None => return false,
        };
        let id = self.rpc_seq.fetch_add(1, Ordering::Relaxed);
        let line = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "lian.refresh",
            "params": {}
        })
        .to_string();
        tx.send(line).await.is_ok()
    }

    pub async fn send_action(&self, plugin_id: &str, task_id: &str, action_id: &str) -> bool {
        let tx = match self.rpc_handles.get(plugin_id) {
            Some(h) => h.tx.clone(),
            None => return false,
        };
        let id = self.rpc_seq.fetch_add(1, Ordering::Relaxed);
        let line = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "lian.action",
            "params": {
                "task_id": task_id,
                "action_id": action_id,
            }
        })
        .to_string();
        tx.send(line).await.is_ok()
    }

    fn spawn_rpc_plugin(&self, state: Arc<AppState>, plugin_id: &str) {
        self.stop_rpc_plugin(plugin_id);

        let (manifest, manifest_dir) = match self.installed.get(plugin_id) {
            Some(p) => (p.manifest.clone(), p.path.parent().map(Path::to_path_buf)),
            None => return,
        };

        let cmd_parts = manifest.effective_command().to_vec();
        if cmd_parts.is_empty() {
            return;
        }

        let (tx, mut rx) = mpsc::channel::<String>(64);
        let cancel = CancelToken::new();
        let mut loop_cancel = cancel.clone();
        let pid_str = plugin_id.to_string();
        let st = Arc::clone(&state);

        let handle = tokio::spawn(async move {
            let mut backoff_sec = 1u64;
            loop {
                if loop_cancel.is_cancelled() {
                    break;
                }

                // Check still enabled
                let still_enabled = st
                    .plugins
                    .installed
                    .get(&pid_str)
                    .map(|p| p.manifest.enabled)
                    .unwrap_or(false);
                if !still_enabled {
                    break;
                }

                let mut cmd = Command::new(&cmd_parts[0]);
                if cmd_parts.len() > 1 {
                    cmd.args(&cmd_parts[1..]);
                }
                if let Some(ref cwd) = manifest.cwd {
                    cmd.current_dir(cwd);
                } else if let Some(ref dir) = manifest_dir {
                    cmd.current_dir(dir);
                }
                cmd.stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .kill_on_drop(true);

                match cmd.spawn() {
                    Ok(mut child) => {
                        backoff_sec = 1;
                        if let Some(mut entry) = st.plugins.installed.get_mut(&pid_str) {
                            entry.running = true;
                            entry.last_error = None;
                        }
                        st.plugins.broadcast_plugins(&st);
                        info!("Started L2 stdio RPC plugin `{}`", pid_str);

                        let mut stdin = match child.stdin.take() {
                            Some(s) => s,
                            None => break,
                        };
                        let stdout = match child.stdout.take() {
                            Some(s) => s,
                            None => break,
                        };

                        // Dedicated background stderr drainer into a bounded 4 KB ring buffer
                        // (prevents 64 KB OS pipe buffer deadlock if plugin writes to stderr).
                        let stderr_ring = Arc::new(StdMutex::new(StderrRing::new()));
                        let stderr_handle = child.stderr.take().map(|mut stderr| {
                            let ring = Arc::clone(&stderr_ring);
                            tokio::spawn(async move {
                                let mut chunk = [0u8; 1024];
                                loop {
                                    match stderr.read(&mut chunk).await {
                                        Ok(0) | Err(_) => break,
                                        Ok(n) => {
                                            if let Ok(mut guard) = ring.lock() {
                                                guard.push_bytes(&chunk[..n]);
                                            }
                                        }
                                    }
                                }
                            })
                        });

                        // Send lian.init handshake
                        let init_msg = json!({
                            "jsonrpc": "2.0",
                            "id": 1,
                            "method": "lian.init",
                            "params": {
                                "plugin_id": pid_str,
                                "node_id": st.node.node_id,
                                "hostname": st.node.hostname,
                                "interval_ms": manifest.interval_ms,
                            }
                        })
                        .to_string();
                        let _ = stdin.write_all(format!("{init_msg}\n").as_bytes()).await;
                        let _ = stdin.flush().await;

                        let mut lines = BufReader::new(stdout).lines();

                        loop {
                            tokio::select! {
                                _ = loop_cancel.cancelled() => {
                                    break;
                                }
                                maybe_out = rx.recv() => {
                                    match maybe_out {
                                        Some(line) => {
                                            if stdin.write_all(format!("{line}\n").as_bytes()).await.is_err() {
                                                break;
                                            }
                                            let _ = stdin.flush().await;
                                        }
                                        None => break,
                                    }
                                }
                                maybe_in = lines.next_line() => {
                                    match maybe_in {
                                        Ok(Some(line)) => {
                                            handle_rpc_line(&st, &pid_str, &line);
                                        }
                                        Ok(None) => break,
                                        Err(e) => {
                                            debug!("RPC plugin {} read error: {}", pid_str, e);
                                            break;
                                        }
                                    }
                                }
                            }
                        }

                        let _ = child.kill().await;
                        let _ = child.wait().await;
                        if let Some(sh) = stderr_handle {
                            let _ = tokio::time::timeout(Duration::from_millis(100), sh).await;
                        }
                        if !loop_cancel.is_cancelled() {
                            if let Ok(guard) = stderr_ring.lock() {
                                if let Some(err_tail) = guard.tail_summary() {
                                    if let Some(mut entry) = st.plugins.installed.get_mut(&pid_str)
                                    {
                                        entry.last_error = Some(err_tail);
                                    }
                                }
                            }
                        }
                    }
                    Err(e) => {
                        warn!("Failed to spawn L2 RPC plugin `{}`: {}", pid_str, e);
                        if let Some(mut entry) = st.plugins.installed.get_mut(&pid_str) {
                            entry.running = false;
                            entry.last_error = Some(e.to_string());
                        }
                        st.plugins.broadcast_plugins(&st);
                    }
                }

                if let Some(mut entry) = st.plugins.installed.get_mut(&pid_str) {
                    entry.running = false;
                }
                st.plugins.broadcast_plugins(&st);

                if loop_cancel.is_cancelled() {
                    break;
                }

                tokio::select! {
                    _ = loop_cancel.cancelled() => break,
                    _ = tokio::time::sleep(Duration::from_secs(backoff_sec)) => {}
                }
                backoff_sec = (backoff_sec * 2).min(30);
            }
        });

        self.rpc_handles.insert(
            plugin_id.to_string(),
            RpcHandle {
                tx,
                cancel,
                abort: handle.abort_handle(),
            },
        );
    }

    fn broadcast_plugins(&self, state: &AppState) {
        state.broadcast(WsServerFrame::PluginsUpdated {
            plugins: self.list_plugins(),
        });
    }
}

fn handle_rpc_line(state: &AppState, plugin_id: &str, line: &str) {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return;
    }
    let msg: Value = match serde_json::from_str(trimmed) {
        Ok(v) => v,
        Err(_) => return,
    };

    let method = match msg.get("method").and_then(|m| m.as_str()) {
        Some(m) => m,
        None => return,
    };
    let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

    match method {
        "task.upsert" | "task/upsert" => {
            if let Ok(req) = serde_json::from_value::<EmitTaskRequest>(params.clone()) {
                let now = now_ms();
                let mut actions = req.actions;
                if actions.is_empty() {
                    actions.push(TaskAction {
                        id: "rerun".into(),
                        label: "Refresh".into(),
                        kind: "plugin_rpc".into(),
                        danger: false,
                    });
                    actions.push(TaskAction {
                        id: "dismiss".into(),
                        label: "Dismiss".into(),
                        kind: "dismiss".into(),
                        danger: false,
                    });
                }
                let task = TaskItem {
                    id: if req.id.contains(':') {
                        req.id
                    } else {
                        format!("{plugin_id}:{}", req.id)
                    },
                    node_id: state.node.node_id.clone(),
                    source_id: plugin_id.to_string(),
                    parent_id: req.parent_id,
                    kind: if req.kind.is_empty() {
                        "plugin.rpc".into()
                    } else {
                        req.kind
                    },
                    title: req.title,
                    status: req.status,
                    severity: req
                        .severity
                        .unwrap_or_else(|| req.status.default_severity()),
                    progress: req.progress,
                    tags: if req.tags.is_empty() {
                        vec!["plugin".into(), plugin_id.to_string()]
                    } else {
                        req.tags
                    },
                    badge: req.badge.unwrap_or_else(|| req.status.as_str().to_string()),
                    summary: req.summary,
                    metrics: req.metrics,
                    payload: req.payload,
                    raw: req.raw,
                    actions,
                    started_at: Some(now),
                    updated_at: now,
                    ttl_ms: req.ttl_ms,
                    space_id: req.space_id,
                    artifacts: req.artifacts,
                    decision: req.decision,
                    telemetry: req.telemetry,
                    context_capsule_id: req.context_capsule_id,
                };
                state.upsert_task(task);
            } else if let Some(title) = params.get("title").and_then(|v| v.as_str()) {
                let status = params
                    .get("status")
                    .and_then(|v| v.as_str())
                    .map(TaskStatus::parse)
                    .unwrap_or(TaskStatus::Running);
                let id = params
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("default");
                let task = TaskItem {
                    id: format!("{plugin_id}:{id}"),
                    node_id: state.node.node_id.clone(),
                    source_id: plugin_id.to_string(),
                    parent_id: None,
                    kind: "plugin.rpc".into(),
                    title: title.into(),
                    status,
                    severity: status.default_severity(),
                    progress: None,
                    tags: vec!["plugin".into(), plugin_id.to_string()],
                    badge: params
                        .get("badge")
                        .and_then(|v| v.as_str())
                        .unwrap_or(status.as_str())
                        .into(),
                    summary: params
                        .get("summary")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .into(),
                    metrics: vec![],
                    payload: params,
                    raw: None,
                    actions: vec![TaskAction {
                        id: "rerun".into(),
                        label: "Refresh".into(),
                        kind: "plugin_rpc".into(),
                        danger: false,
                    }],
                    started_at: Some(now_ms()),
                    updated_at: now_ms(),
                    ttl_ms: None,
                    space_id: None,
                    artifacts: vec![],
                    decision: None,
                    telemetry: None,
                    context_capsule_id: None,
                };
                state.upsert_task(task);
            }
        }
        "task.remove" | "task/remove" => {
            if let Some(id) = params.get("id").and_then(|v| v.as_str()) {
                let full_id = if id.contains(':') {
                    id.to_string()
                } else {
                    format!("{plugin_id}:{id}")
                };
                state.remove_task(&full_id);
            }
        }
        _ => {}
    }
}
