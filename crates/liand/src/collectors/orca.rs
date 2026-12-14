use std::collections::HashSet;
use std::path::PathBuf;
use std::time::SystemTime;

use lian_core::{now_ms, MetricKv, SourceConfig, TaskAction, TaskItem, TaskSeverity, TaskStatus};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use tracing::debug;

use crate::state::AppState;

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileSig {
    mtime: Option<SystemTime>,
    len: u64,
}

fn file_sig(path: &std::path::Path) -> Option<FileSig> {
    let meta = path.metadata().ok()?;
    Some(FileSig {
        mtime: meta.modified().ok(),
        len: meta.len(),
    })
}

/// Read-only, WAL-mtime-gated adapter for Orca (`~/.orca/agent-session-domain.db`).
/// Never writes to Orca's DB and never reads secrets/keys.
pub struct OrcaAdapter {
    last_sig: Option<(Option<FileSig>, Option<FileSig>)>,
}

impl OrcaAdapter {
    pub fn new() -> Self {
        Self { last_sig: None }
    }

    pub fn poll(&mut self, state: &AppState, source: &SourceConfig, force: bool) {
        age_sessions(state, source);
        let orca_dir = orca_home_dir();
        let db_path = orca_dir.join("agent-session-domain.db");
        let db_sig = file_sig(&db_path);
        if db_sig.is_none() {
            self.last_sig = None;
            reconcile_sessions(state, source, &HashSet::new());
            return;
        }

        // Check both main DB and WAL file (mtime + size) to skip SQLite open/query when idle.
        let wal_path = orca_dir.join("agent-session-domain.db-wal");
        let current_sig = (db_sig, file_sig(&wal_path));

        if !force && self.last_sig == Some(current_sig) {
            return;
        }

        let conn = match Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) {
            Ok(c) => c,
            Err(e) => {
                debug!("Unable to open Orca DB read-only: {}", e);
                return;
            }
        };
        let _ = conn.busy_timeout(std::time::Duration::from_millis(400));

        let mut stmt = match conn
            .prepare("SELECT session_id, record_json, adopted_native_id FROM agent_session_records")
        {
            Ok(s) => s,
            Err(e) => {
                debug!("Orca schema mismatch (gracefully ignored): {}", e);
                return;
            }
        };

        let rows = match stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        }) {
            Ok(r) => r,
            Err(_) => return,
        };

        let now = now_ms();
        let mut live_count = 0usize;
        let mut total_count = 0usize;
        let mut active_ids = HashSet::new();

        for row in rows {
            let Ok((session_id, record_json, adopted_native_id)) = row else {
                // Never reconcile against an incomplete read.
                return;
            };
            active_ids.insert(format!("orca:{session_id}"));
            let rec: Value = match serde_json::from_str(&record_json) {
                Ok(v) => v,
                Err(_) => continue,
            };
            total_count += 1;

            let provider = rec
                .get("provider")
                .and_then(|v| v.as_str())
                .unwrap_or("agent");
            let conv_name = rec
                .get("conversationName")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty());
            let workspace_id = rec
                .pointer("/location/workspaceId")
                .and_then(|v| v.as_str())
                .unwrap_or("workspace");
            let model = rec
                .pointer("/options/model")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let claim_status = rec
                .pointer("/lease/claimStatus")
                .and_then(|v| v.as_str())
                .unwrap_or("released");
            let turn_state = rec
                .pointer("/lastTurn/state")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let turn_outcome = rec
                .pointer("/lastTurn/outcome")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let prompt_preview = rec
                .pointer("/lastTurn/prompt")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let updated_at = rec
                .get("updatedAt")
                .and_then(|v| v.as_i64())
                .or_else(|| rec.pointer("/lastTurn/at").and_then(|v| v.as_i64()))
                .unwrap_or(now);
            let created_at = rec.get("createdAt").and_then(|v| v.as_i64());

            let is_live = claim_status == "live";
            if is_live {
                live_count += 1;
            }

            if now.saturating_sub(updated_at) >= 4 * 60 * 60 * 1000 {
                state.remove_task(&format!("orca:{session_id}"));
                continue;
            }
            let (status, severity, badge) = match (is_live, turn_state, turn_outcome) {
                (true, "open", _) if now.saturating_sub(updated_at) < 15 * 60 * 1000 => {
                    (TaskStatus::Running, TaskSeverity::Info, "running".into())
                }
                (true, "open", _) => (TaskStatus::Idle, TaskSeverity::Info, "stale · idle".into()),
                (true, "settled", "error" | "failed") => {
                    (TaskStatus::Failed, TaskSeverity::Critical, "failed".into())
                }
                (true, "settled", _) => {
                    let age = now.saturating_sub(updated_at);
                    if age < 15 * 60 * 1000 {
                        (
                            TaskStatus::WaitingInput,
                            TaskSeverity::Attention,
                            "awaiting input".into(),
                        )
                    } else {
                        (TaskStatus::Idle, TaskSeverity::Info, "live · idle".into())
                    }
                }
                (true, _, _) => (TaskStatus::Idle, TaskSeverity::Info, "live".into()),
                (false, "settled", "success") => {
                    (TaskStatus::Succeeded, TaskSeverity::Info, "settled".into())
                }
                (false, _, "error" | "failed") => {
                    (TaskStatus::Failed, TaskSeverity::Warning, "failed".into())
                }
                _ => (TaskStatus::Idle, TaskSeverity::Info, "idle".into()),
            };

            let title = match conv_name {
                Some(name) => format!("Orca · {}", truncate(name, 42)),
                None => format!("Orca · {} ({})", provider, short_id(&session_id)),
            };

            let summary = if !prompt_preview.is_empty() {
                format!(
                    "[{}] {}",
                    provider,
                    truncate(&prompt_preview.replace('\n', " "), 95)
                )
            } else {
                format!("Provider: {} · Lease: {}", provider, claim_status)
            };

            let mut metrics = vec![
                MetricKv {
                    label: "Provider".into(),
                    value: provider.into(),
                    unit: None,
                    tone: Some("neutral".into()),
                },
                MetricKv {
                    label: "Lease".into(),
                    value: claim_status.into(),
                    unit: None,
                    tone: Some(if is_live { "ok" } else { "neutral" }.into()),
                },
            ];
            if !model.is_empty() {
                metrics.push(MetricKv {
                    label: "Model".into(),
                    value: truncate(model, 28),
                    unit: None,
                    tone: Some("neutral".into()),
                });
            }
            if !turn_state.is_empty() {
                metrics.push(MetricKv {
                    label: "Turn".into(),
                    value: turn_state.into(),
                    unit: None,
                    tone: Some(
                        if turn_state == "open" {
                            "ok"
                        } else {
                            "neutral"
                        }
                        .into(),
                    ),
                });
            }

            let orca_task_id = format!("orca:{session_id}");

            // Register native ID link for automatic parent-child deduplication with Claude/Codex!
            if let Some(ref native_id) = adopted_native_id {
                if !native_id.is_empty() {
                    state.register_orca_link(native_id, &orca_task_id);
                }
            }

            let mut tags = source.tags.clone();
            tags.push(format!("provider:{provider}"));

            let task = TaskItem {
                id: orca_task_id,
                node_id: state.node.node_id.clone(),
                source_id: source.id.clone(),
                parent_id: None,
                space_id: None,
                artifacts: vec![],
                decision: None,
                telemetry: None,
                context_capsule_id: None,
                kind: "orca.session".into(),
                title,
                status,
                severity,
                progress: None,
                tags,
                badge,
                summary,
                metrics,
                payload: json!({
                    "session_id": session_id,
                    "provider": provider,
                    "workspace_id": workspace_id,
                    "model": model,
                    "claim_status": claim_status,
                    "turn_state": turn_state,
                    "turn_outcome": turn_outcome,
                    "adopted_native_id": adopted_native_id,
                }),
                raw: None,
                actions: vec![
                    TaskAction {
                        id: "focus".into(),
                        label: "Focus".into(),
                        kind: "focus".into(),
                        danger: false,
                    },
                    TaskAction {
                        id: "mute".into(),
                        label: "Mute".into(),
                        kind: "mute".into(),
                        danger: false,
                    },
                ],
                started_at: created_at,
                updated_at,
                ttl_ms: Some(4 * 60 * 60 * 1000),
            };

            state.upsert_collected_task(task);
        }

        debug!(
            "Orca passive poll complete: {} sessions ({} live)",
            total_count, live_count
        );
        reconcile_sessions(state, source, &active_ids);
        self.last_sig = Some(current_sig);
    }
}

fn reconcile_sessions(state: &AppState, source: &SourceConfig, active: &HashSet<String>) {
    let deleted: Vec<String> = state
        .tasks
        .iter()
        .filter(|task| {
            task.node_id == state.node.node_id
                && task.source_id == source.id
                && task.kind == "orca.session"
                && task.payload.get("claim_status").is_some()
                && !active.contains(&task.id)
        })
        .map(|task| task.id.clone())
        .collect();
    for id in deleted {
        state.remove_task(&id);
    }
}

fn age_sessions(state: &AppState, source: &SourceConfig) {
    let now = now_ms();
    let tasks: Vec<TaskItem> = state
        .tasks
        .iter()
        .filter(|task| {
            task.node_id == state.node.node_id
                && task.source_id == source.id
                && task.kind == "orca.session"
        })
        .map(|task| task.value().clone())
        .collect();
    for mut task in tasks {
        let age = now.saturating_sub(task.updated_at);
        if age >= 4 * 60 * 60 * 1000 {
            state.remove_task(&task.id);
        } else if age >= 15 * 60 * 1000
            && matches!(task.status, TaskStatus::Running | TaskStatus::WaitingInput)
        {
            task.status = TaskStatus::Idle;
            task.severity = TaskSeverity::Info;
            task.badge = "stale · idle".into();
            task.decision = None;
            task.ttl_ms = Some(4 * 60 * 60 * 1000);
            state.upsert_collected_task(task);
        }
    }
}

/// Optional direct Orca hook ingest (`/v1/hooks/orca`).
pub fn ingest_hook(state: &AppState, body: Value) {
    let session_id = body
        .get("session_id")
        .or_else(|| body.get("sessionId"))
        .and_then(|v| v.as_str())
        .unwrap_or("hook");
    let status_str = body
        .get("status")
        .or_else(|| body.get("state"))
        .and_then(|v| v.as_str())
        .unwrap_or("running");
    let status = TaskStatus::parse(status_str);
    let title = body
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("Orca Event");
    let summary = body
        .get("summary")
        .or_else(|| body.get("message"))
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let task = TaskItem {
        id: format!("orca:{session_id}"),
        node_id: state.node.node_id.clone(),
        source_id: "orca".into(),
        parent_id: None,
        space_id: None,
        artifacts: vec![],
        decision: None,
        telemetry: None,
        context_capsule_id: None,
        kind: "orca.session".into(),
        title: format!("Orca · {title}"),
        status,
        severity: status.default_severity(),
        progress: None,
        tags: vec!["agent".into(), "orca".into()],
        badge: status.as_str().into(),
        summary: truncate(summary, 110),
        metrics: vec![],
        payload: body,
        raw: None,
        actions: vec![],
        started_at: None,
        updated_at: now_ms(),
        ttl_ms: Some(4 * 60 * 60 * 1000),
    };
    state.upsert_collected_task(task);
}

pub fn orca_home_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("ORCA_HOME") {
        return PathBuf::from(custom);
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".orca")
}

fn short_id(s: &str) -> &str {
    s.get(..8).unwrap_or(s)
}

fn truncate(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}
