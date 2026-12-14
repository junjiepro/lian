use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use lian_core::{now_ms, AgentTelemetry, MetricKv, TaskItem, TaskSeverity, TaskStatus};
use serde_json::{json, Value};

use super::claude_code::{enrich_hook_telemetry, update_telemetry};
use crate::state::AppState;

const MAX_TAIL_READ_BYTES: u64 = 256 * 1024;
const MAX_FIRST_LINE_BYTES: usize = 64 * 1024;

#[derive(Clone)]
struct CodexFileCursor {
    mtime: Option<SystemTime>,
    byte_offset: u64,
    skip_until_newline: bool,
    cached_summary: Option<String>,
    cached_cwd: Option<String>,
    cached_session_id: Option<String>,
    telemetry: AgentTelemetry,
    last_status: Option<TaskStatus>,
}

static CODEX_CURSORS: OnceLock<Mutex<HashMap<PathBuf, CodexFileCursor>>> = OnceLock::new();

fn cursors_lock() -> &'static Mutex<HashMap<PathBuf, CodexFileCursor>> {
    CODEX_CURSORS.get_or_init(|| Mutex::new(HashMap::new()))
}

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

    let mut telemetry = existing
        .as_ref()
        .and_then(|t| t.telemetry.clone())
        .unwrap_or_default();
    update_telemetry(&mut telemetry, &body);
    if status != TaskStatus::Running {
        telemetry.current_tool = None;
    }
    let mut task = TaskItem {
        id: task_id,
        node_id: state.node.node_id.clone(),
        source_id: "codex".into(),
        parent_id: existing.as_ref().and_then(|e| e.parent_id.clone()),
        space_id: existing.as_ref().and_then(|e| e.space_id.clone()),
        artifacts: existing
            .as_ref()
            .map(|e| e.artifacts.clone())
            .unwrap_or_default(),
        decision: if status == TaskStatus::WaitingInput {
            existing.as_ref().and_then(|e| e.decision.clone())
        } else {
            None
        },
        telemetry: Some(telemetry),
        context_capsule_id: existing.as_ref().and_then(|e| e.context_capsule_id.clone()),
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
                tone: Some(
                    if status == TaskStatus::WaitingInput {
                        "warn"
                    } else {
                        "neutral"
                    }
                    .into(),
                ),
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
            "_meta": { "hook_ts_ms": now_ms() },
        }),
        raw: None,
        actions: vec![],
        started_at: existing
            .as_ref()
            .and_then(|e| e.started_at)
            .or_else(|| Some(now_ms())),
        updated_at: now_ms(),
        ttl_ms: Some(4 * 60 * 60 * 1000),
    };

    state.guardrails.record_hook_failure(&mut task, &body);
    state.upsert_collected_task(task);
}

/// Passive scanner for recent Codex JSONL sessions under `$CODEX_HOME/sessions` or `~/.codex/sessions`.
/// Sorts by mtime descending before taking top 12, tails files incrementally from `byte_offset`,
/// and emits static status/snippet text (zero ticking timestamps).
pub fn poll_sessions(state: &AppState) {
    age_hook_sessions(state);
    let root = codex_sessions_dir();
    if !root.is_dir() {
        return;
    }

    let mut recent_files = Vec::new();
    collect_recent_jsonl(&root, Duration::from_secs(30 * 60), 0, &mut recent_files);

    // Sort descending by mtime BEFORE taking top 12 so newest sessions are never truncated.
    recent_files.sort_by(|a, b| b.1.cmp(&a.1));

    let now = now_ms();
    let mut active_paths = HashSet::new();

    for (path, modified_ms, mtime, file_len) in recent_files.into_iter().take(12) {
        active_paths.insert(path.clone());

        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("session");
        let prev = cursors_lock()
            .lock()
            .ok()
            .and_then(|map| map.get(&path).cloned());
        let task_id = format!(
            "codex:{}",
            prev.as_ref()
                .and_then(|c| c.cached_session_id.as_deref())
                .unwrap_or(stem)
        );

        // Tail changed records first; the canonical-ID check below preserves hook
        // status while still adding transcript usage when notify wins the race.

        let age_ms = now.saturating_sub(modified_ms);
        let status = if age_ms < 25_000 {
            TaskStatus::Running
        } else if age_ms < 5 * 60 * 1000 {
            TaskStatus::WaitingInput
        } else {
            TaskStatus::Idle
        };

        let unchanged = prev
            .as_ref()
            .map(|c| c.mtime == mtime && c.byte_offset == file_len)
            .unwrap_or(false);

        // If file is unchanged, status hasn't transitioned, and task is already in state -> zero work!
        if unchanged
            && prev.as_ref().and_then(|c| c.last_status) == Some(status)
            && state.tasks.contains_key(&task_id)
        {
            continue;
        }

        let mut cursor = prev.unwrap_or(CodexFileCursor {
            mtime: None,
            byte_offset: 0,
            skip_until_newline: false,
            cached_summary: None,
            cached_cwd: None,
            cached_session_id: None,
            telemetry: AgentTelemetry::default(),
            last_status: None,
        });

        if !unchanged {
            tail_codex_jsonl(&path, file_len, &mut cursor);
            cursor.mtime = mtime;
        }
        cursor.last_status = Some(status);

        let cached_summary = cursor.cached_summary.clone();
        let cached_cwd = cursor.cached_cwd.clone();
        let telemetry = cursor.telemetry.clone();
        let task_id = format!(
            "codex:{}",
            cursor.cached_session_id.as_deref().unwrap_or(stem)
        );

        if let Ok(mut map) = cursors_lock().lock() {
            map.insert(path.clone(), cursor);
        }

        // The first session_meta record supplies the canonical ID, which may differ from
        // a rollout filename. Preserve a newer hook after resolving that ID as well.
        let existing = state.tasks.get(&task_id).map(|t| t.value().clone());
        if existing
            .as_ref()
            .is_some_and(|t| t.updated_at >= modified_ms && t.payload.get("event_type").is_some())
        {
            if !unchanged {
                enrich_hook_telemetry(state, &task_id, &telemetry);
            }
            continue;
        }
        let cwd = cached_cwd.as_deref().unwrap_or("");
        let project = if !cwd.is_empty() {
            basename_or(cwd, "Codex")
        } else {
            truncate(stem, 28)
        };

        let mut tags = vec!["agent".into(), "codex".into()];
        if !cwd.is_empty() {
            tags.push(format!("repo:{project}"));
        }

        let summary = cached_summary.unwrap_or_else(|| match status {
            TaskStatus::Running => "Session active".into(),
            TaskStatus::WaitingInput => "Awaiting next prompt".into(),
            _ => "Session idle".into(),
        });

        let mut metrics = vec![MetricKv {
            label: "State".into(),
            value: status.as_str().into(),
            unit: None,
            tone: Some(
                match status {
                    TaskStatus::Running => "ok",
                    TaskStatus::WaitingInput => "warn",
                    _ => "neutral",
                }
                .into(),
            ),
        }];
        if !cwd.is_empty() {
            metrics.push(MetricKv {
                label: "Project".into(),
                value: project.clone(),
                unit: None,
                tone: Some("neutral".into()),
            });
        }

        let task = TaskItem {
            id: task_id,
            node_id: state.node.node_id.clone(),
            source_id: "codex".into(),
            parent_id: existing.as_ref().and_then(|t| t.parent_id.clone()),
            space_id: existing.as_ref().and_then(|t| t.space_id.clone()),
            artifacts: existing
                .as_ref()
                .map(|t| t.artifacts.clone())
                .unwrap_or_default(),
            decision: if status == TaskStatus::WaitingInput {
                existing.as_ref().and_then(|t| t.decision.clone())
            } else {
                None
            },
            telemetry: Some(telemetry),
            context_capsule_id: existing.as_ref().and_then(|t| t.context_capsule_id.clone()),
            kind: "agent.session".into(),
            title: format!("Codex · {project}"),
            status,
            severity: status.default_severity(),
            progress: None,
            tags,
            badge: status.as_str().into(),
            summary,
            metrics,
            payload: json!({
                "provider": "codex",
                "cwd": cwd,
                "session_file": path.to_string_lossy(),
            }),
            raw: None,
            actions: vec![],
            started_at: None,
            updated_at: modified_ms,
            ttl_ms: Some(30 * 60 * 1000),
        };
        state.upsert_collected_task(task);
    }

    // Prune cursor entries no longer among active recent files.
    if let Ok(mut map) = cursors_lock().lock() {
        map.retain(|p, _| active_paths.contains(p));
    }
}

fn age_hook_sessions(state: &AppState) {
    let now = now_ms();
    let hooks: Vec<TaskItem> = state
        .tasks
        .iter()
        .filter(|task| {
            task.source_id == "codex"
                && task.node_id == state.node.node_id
                && task.payload.get("event_type").is_some()
        })
        .map(|task| task.value().clone())
        .collect();
    for mut task in hooks {
        let activity = task
            .payload
            .pointer("/_meta/hook_ts_ms")
            .and_then(Value::as_i64)
            .unwrap_or(task.updated_at);
        let age = now.saturating_sub(activity);
        if age >= 30 * 60 * 1000 {
            state.remove_task(&task.id);
            continue;
        }
        let status = match task.status {
            TaskStatus::Running | TaskStatus::WaitingInput if age >= 5 * 60 * 1000 => {
                TaskStatus::Idle
            }
            TaskStatus::Running if age >= 25_000 => TaskStatus::WaitingInput,
            _ => continue,
        };
        task.status = status;
        task.severity = status.default_severity();
        task.badge = status.as_str().into();
        if status == TaskStatus::Idle {
            task.decision = None;
        }
        // Aging isn't activity: don't move the clock forward or restart the TTL.
        task.updated_at = activity;
        task.ttl_ms = Some(30 * 60 * 1000);
        state.upsert_collected_task(task);
    }
}

fn tail_codex_jsonl(path: &Path, file_len: u64, cursor: &mut CodexFileCursor) {
    if file_len < cursor.byte_offset {
        cursor.byte_offset = 0;
        cursor.skip_until_newline = false;
        cursor.cached_summary = None;
        cursor.cached_cwd = None;
        cursor.cached_session_id = None;
        cursor.telemetry = AgentTelemetry::default();
    }

    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(_) => return,
    };

    let mut read_start = cursor.byte_offset;
    let mut jumped_mid_file = false;

    // On first read of a large file, peek the first line for session_meta `cwd` before seeking to tail.
    if read_start == 0 && file_len > MAX_TAIL_READ_BYTES {
        let mut head = Vec::new();
        if Read::by_ref(&mut file)
            .take(MAX_FIRST_LINE_BYTES as u64)
            .read_to_end(&mut head)
            .is_ok()
        {
            if let Some(first_nl) = head.iter().position(|&b| b == b'\n') {
                let first_line = String::from_utf8_lossy(&head[..first_nl]);
                parse_codex_jsonl_line(&first_line, cursor);
            }
        }
        read_start = file_len - MAX_TAIL_READ_BYTES;
        jumped_mid_file = true;
    }

    if !cursor.skip_until_newline
        && file_len > read_start
        && file_len - read_start > MAX_TAIL_READ_BYTES
    {
        read_start = file_len - MAX_TAIL_READ_BYTES;
        jumped_mid_file = true;
    }

    if file.seek(SeekFrom::Start(read_start)).is_err() {
        return;
    }

    let mut buf = Vec::new();
    if file
        .take(MAX_TAIL_READ_BYTES)
        .read_to_end(&mut buf)
        .is_err()
    {
        return;
    }

    if let Some(last_nl) = buf.iter().rposition(|&b| b == b'\n') {
        let parse_start = if jumped_mid_file || cursor.skip_until_newline {
            buf.iter()
                .position(|&b| b == b'\n')
                .map(|i| i + 1)
                .unwrap_or(buf.len())
        } else {
            0
        };
        if parse_start <= last_nl {
            let text = String::from_utf8_lossy(&buf[parse_start..=last_nl]);
            for line in text.lines() {
                parse_codex_jsonl_line(line, cursor);
            }
        }
        cursor.byte_offset = read_start + (last_nl as u64) + 1;
        cursor.skip_until_newline = false;
    } else if buf.len() == MAX_TAIL_READ_BYTES as usize {
        // Discard an oversized record in bounded chunks, including its tail.
        cursor.byte_offset = read_start + (buf.len() as u64);
        cursor.skip_until_newline = true;
    }
    // Short reads without a newline retain the cursor until the writer flushes.
}

fn parse_codex_jsonl_line(line: &str, cursor: &mut CodexFileCursor) {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return;
    }
    let v: Value = match serde_json::from_str(trimmed) {
        Ok(val) => val,
        Err(_) => return,
    };

    update_telemetry(&mut cursor.telemetry, &v);
    if v.get("type").and_then(Value::as_str) == Some("session_meta") {
        if let Some(id) = v
            .pointer("/payload/id")
            .or_else(|| v.pointer("/payload/session_id"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            cursor.cached_session_id = Some(id.to_string());
        }
    }
    // Extract workspace `cwd` from `session_meta` or top-level fields.
    if let Some(cwd) = v
        .pointer("/payload/cwd")
        .or_else(|| v.get("cwd"))
        .and_then(|x| x.as_str())
        .filter(|s| !s.trim().is_empty())
    {
        cursor.cached_cwd = Some(cwd.to_string());
    }

    // Extract concise user/assistant message snippet from Codex rollout JSONL schemas.
    if let Some(msg) = extract_snippet_from_value(&v) {
        let one_line = msg.replace('\n', " ");
        let clean = one_line.trim();
        if !clean.is_empty() {
            cursor.cached_summary = Some(truncate(clean, 110));
        }
    }
}

fn extract_snippet_from_value(v: &Value) -> Option<&str> {
    // 1. Codex `event_msg`: {"type":"event_msg","payload":{"type":"user_message"|"agent_message","message":"..."}}
    if v.get("type").and_then(|t| t.as_str()) == Some("event_msg") {
        let ev_type = v
            .pointer("/payload/type")
            .and_then(|t| t.as_str())
            .unwrap_or("");
        if matches!(ev_type, "user_message" | "agent_message" | "task_complete") {
            if let Some(m) = v
                .pointer("/payload/message")
                .or_else(|| v.pointer("/payload/last_agent_message"))
                .and_then(|x| x.as_str())
            {
                return Some(m);
            }
        }
    }

    // 2. Codex `response_item`: {"type":"response_item","payload":{"type":"message","role":"user"|"assistant","content":[{"text":"..."}]}}
    if let Some(payload) = v.get("payload") {
        if payload.get("type").and_then(|t| t.as_str()) == Some("message") {
            if let Some(arr) = payload.get("content").and_then(|c| c.as_array()) {
                for item in arr {
                    if let Some(txt) = item.get("text").and_then(|t| t.as_str()) {
                        if !txt.trim().is_empty() {
                            return Some(txt);
                        }
                    }
                }
            } else if let Some(txt) = payload.get("content").and_then(|c| c.as_str()) {
                return Some(txt);
            }
        }
    }

    // 3. Flat message schemas
    if matches!(
        v.get("role").and_then(|r| r.as_str()),
        Some("user" | "assistant")
    ) {
        if let Some(txt) = v.get("content").and_then(|c| c.as_str()) {
            return Some(txt);
        }
    }

    None
}

pub fn codex_sessions_dir() -> PathBuf {
    if let Ok(home) = std::env::var("CODEX_HOME") {
        return PathBuf::from(home).join("sessions");
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".codex")
        .join("sessions")
}

fn collect_recent_jsonl(
    dir: &Path,
    max_age: Duration,
    depth: usize,
    out: &mut Vec<(PathBuf, i64, Option<SystemTime>, u64)>,
) {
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
                            out.push((path, ms, Some(mtime), meta.len()));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_session_meta_head_keeps_canonical_identity() {
        let path = std::env::temp_dir().join(format!("lian-codex-{}.jsonl", uuid::Uuid::new_v4()));
        let mut text = json!({"type": "session_meta", "payload": {"id": "canonical", "cwd": "/repo/codex", "extra": "x".repeat(8000)}}).to_string();
        text.push('\n');
        for _ in 0..10_000 {
            text.push_str("{\"type\":\"event_msg\",\"payload\":{\"type\":\"agent_message\",\"message\":\"Working\"}}\n");
        }
        std::fs::write(&path, &text).unwrap();
        let mut cursor = CodexFileCursor {
            mtime: None,
            byte_offset: 0,
            skip_until_newline: false,
            cached_summary: None,
            cached_cwd: None,
            cached_session_id: None,
            telemetry: AgentTelemetry::default(),
            last_status: None,
        };
        tail_codex_jsonl(&path, text.len() as u64, &mut cursor);
        assert_eq!(cursor.cached_session_id.as_deref(), Some("canonical"));
        assert_eq!(cursor.cached_cwd.as_deref(), Some("/repo/codex"));
        std::fs::remove_file(path).unwrap();
    }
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
