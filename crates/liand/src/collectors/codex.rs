use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use lian_core::{now_ms, MetricKv, TaskItem, TaskSeverity, TaskStatus};
use serde_json::{json, Value};

use crate::state::AppState;

/// Ingest Codex CLI `notify` hook payload (from `lian hook codex`).
pub fn ingest_hook(state: &AppState, body: Value) {
    let event_type = body
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("agent-turn-complete");

    let thread_id = body
        .get("thread-id")
        .or_else(|| body.get("thread_id"))
        .or_else(|| body.get("session_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("default");

    let cwd = body.get("cwd").and_then(|v| v.as_str()).unwrap_or("");
    let project = basename_or(cwd, "Codex");

    let last_msg = body
        .get("last-assistant-message")
        .or_else(|| body.get("last_assistant_message"))
        .or_else(|| body.get("message"))
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let (status, severity, badge, summary) = match event_type {
        "agent-turn-complete" | "turn.completed" => (
            TaskStatus::WaitingInput,
            TaskSeverity::Attention,
            "turn done".into(),
            if last_msg.is_empty() {
                "Turn complete · awaiting next prompt".into()
            } else {
                truncate(last_msg, 110)
            },
        ),
        "approval-requested" | "waiting_input" => (
            TaskStatus::WaitingInput,
            TaskSeverity::Attention,
            "approval".into(),
            if last_msg.is_empty() {
                "Approval requested".into()
            } else {
                truncate(last_msg, 110)
            },
        ),
        "turn.started" | "running" => (
            TaskStatus::Running,
            TaskSeverity::Info,
            "working".into(),
            "Codex executing turn…".into(),
        ),
        "error" | "turn.failed" => (
            TaskStatus::Failed,
            TaskSeverity::Critical,
            "failed".into(),
            truncate(last_msg, 110),
        ),
        _ => (
            TaskStatus::Idle,
            TaskSeverity::Info,
            event_type.to_string(),
            format!("Codex event: {event_type}"),
        ),
    };

    let task_id = format!("codex:{thread_id}");
    let existing = state.tasks.get(&task_id).map(|e| e.value().clone());

    let mut tags = vec!["agent".into(), "codex".into()];
    if !project.is_empty() {
        tags.push(format!("repo:{project}"));
    }

    let task = TaskItem {
        id: task_id,
        node_id: state.node.node_id.clone(),
        source_id: "codex".into(),
        parent_id: existing.and_then(|e| e.parent_id),
        kind: "agent.session".into(),
        title: format!("Codex · {project}"),
        status,
        severity,
        progress: None,
        tags,
        badge,
        summary,
        metrics: vec![
            MetricKv {
                label: "Event".into(),
                value: event_type.into(),
                unit: None,
                tone: Some(if status == TaskStatus::WaitingInput { "warn" } else { "neutral" }.into()),
            },
            MetricKv {
                label: "Project".into(),
                value: project,
                unit: None,
                tone: Some("neutral".into()),
            },
        ],
        payload: json!({
            "provider": "codex",
            "thread_id": thread_id,
            "turn_id": body.get("turn-id").or_else(|| body.get("turn_id")),
            "cwd": cwd,
            "event_type": event_type,
        }),
        raw: None,
        actions: vec![],
        started_at: Some(now_ms()),
        updated_at: now_ms(),
        ttl_ms: Some(4 * 60 * 60 * 1000),
    };

    state.upsert_task(task);
}

/// Passive scanner for recent Codex JSONL sessions under `$CODEX_HOME/sessions` or `~/.codex/sessions`.
pub fn poll_sessions(state: &AppState) {
    let root = codex_sessions_dir();
    if !root.is_dir() {
        return;
    }

    let mut recent_files = Vec::new();
    collect_recent_jsonl(&root, Duration::from_secs(30 * 60), 0, &mut recent_files);

    let now = now_ms();
    for (path, modified_ms) in recent_files.into_iter().take(12) {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("session");
        let task_id = format!("codex:{stem}");

        // Don't overwrite a fresher hook update
        if let Some(existing) = state.tasks.get(&task_id) {
            if existing.updated_at >= modified_ms {
                continue;
            }
        }

        let age_ms = now.saturating_sub(modified_ms);
        let status = if age_ms < 25_000 {
            TaskStatus::Running
        } else if age_ms < 5 * 60 * 1000 {
            TaskStatus::WaitingInput
        } else {
            TaskStatus::Idle
        };

        let task = TaskItem {
            id: task_id,
            node_id: state.node.node_id.clone(),
            source_id: "codex".into(),
            parent_id: None,
            kind: "agent.session".into(),
            title: format!("Codex · {}", truncate(stem, 28)),
            status,
            severity: status.default_severity(),
            progress: None,
            tags: vec!["agent".into(), "codex".into()],
            badge: status.as_str().into(),
            summary: format!("Session active {}s ago", age_ms / 1000),
            metrics: vec![MetricKv {
                label: "Updated".into(),
                value: format!("{}s ago", age_ms / 1000),
                unit: None,
                tone: Some("neutral".into()),
            }],
            payload: json!({
                "provider": "codex",
                "session_file": path.to_string_lossy(),
            }),
            raw: None,
            actions: vec![],
            started_at: None,
            updated_at: modified_ms,
            ttl_ms: Some(30 * 60 * 1000),
        };
        state.upsert_task(task);
    }
}

fn codex_sessions_dir() -> PathBuf {
    if let Ok(home) = std::env::var("CODEX_HOME") {
        return PathBuf::from(home).join("sessions");
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".codex")
        .join("sessions")
}

fn collect_recent_jsonl(dir: &Path, max_age: Duration, depth: usize, out: &mut Vec<(PathBuf, i64)>) {
    if depth > 4 {
        return;
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_recent_jsonl(&path, max_age, depth + 1, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            if let Ok(meta) = entry.metadata() {
                if let Ok(mtime) = meta.modified() {
                    if let Ok(age) = now.duration_since(mtime) {
                        if age <= max_age {
                            let ms = mtime
                                .duration_since(SystemTime::UNIX_EPOCH)
                                .map(|d| d.as_millis() as i64)
                                .unwrap_or(0);
                            out.push((path, ms));
                        }
                    }
                }
            }
        }
    }
}

fn basename_or(path: &str, fallback: &str) -> String {
    if path.trim().is_empty() {
        return fallback.to_string();
    }
    Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
        .to_string()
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
