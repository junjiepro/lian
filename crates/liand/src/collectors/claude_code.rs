use std::path::{Path, PathBuf};

use lian_core::{now_ms, MetricKv, TaskAction, TaskItem, TaskSeverity, TaskStatus};
use serde_json::{json, Value};

use crate::state::AppState;

/// Ingest real-time Claude Code Hook JSON payload (from `lian hook claude-code`).
pub fn ingest_hook(state: &AppState, body: Value) {
    let event = body
        .get("hook_event_name")
        .or_else(|| body.get("event"))
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown");

    let session_id = body
        .get("session_id")
        .and_then(|v| v.as_str())
        .unwrap_or("default");

    let cwd = body.get("cwd").and_then(|v| v.as_str()).unwrap_or("");
    let project = basename_or(cwd, "Claude Code");
    let task_id = format!("claude-code:{session_id}");

    if event == "SessionEnd" {
        state.remove_task(&task_id);
        return;
    }

    let tool_name = body.get("tool_name").and_then(|v| v.as_str());
    let notif_type = body.get("notification_type").and_then(|v| v.as_str());
    let message = body.get("message").and_then(|v| v.as_str());

    let (status, severity, badge, summary) = match event {
        "SessionStart" => (
            TaskStatus::Idle,
            TaskSeverity::Info,
            "ready".into(),
            format!("Session started in {project}"),
        ),
        "UserPromptSubmit" => (
            TaskStatus::Running,
            TaskSeverity::Info,
            "thinking".into(),
            "Processing user prompt…".into(),
        ),
        "PreToolUse" => {
            let t = tool_name.unwrap_or("tool");
            (
                TaskStatus::Running,
                TaskSeverity::Info,
                format!("tool:{t}"),
                format!("Running {t}…"),
            )
        }
        "PostToolUse" => {
            let t = tool_name.unwrap_or("tool");
            (
                TaskStatus::Running,
                TaskSeverity::Info,
                "working".into(),
                format!("Completed {t}, continuing…"),
            )
        }
        "PostToolUseFailure" => {
            let t = tool_name.unwrap_or("tool");
            (
                TaskStatus::Failed,
                TaskSeverity::Warning,
                format!("err:{t}"),
                format!("Tool {t} failed"),
            )
        }
        "SubagentStart" => (
            TaskStatus::Running,
            TaskSeverity::Info,
            "subagent".into(),
            "Subagent running…".into(),
        ),
        "SubagentStop" => (
            TaskStatus::Running,
            TaskSeverity::Info,
            "working".into(),
            "Subagent finished".into(),
        ),
        "Notification" => {
            let needs_input = matches!(
                notif_type,
                Some("permission_prompt" | "elicitation_dialog" | "idle_prompt") | None
            );
            let sum = message
                .map(|m| truncate(m, 110))
                .unwrap_or_else(|| format!("Needs attention ({})", notif_type.unwrap_or("prompt")));
            if needs_input {
                (
                    TaskStatus::WaitingInput,
                    TaskSeverity::Attention,
                    "needs input".into(),
                    sum,
                )
            } else {
                (TaskStatus::Idle, TaskSeverity::Info, "notice".into(), sum)
            }
        }
        "Stop" => (
            TaskStatus::WaitingInput,
            TaskSeverity::Attention,
            "turn done".into(),
            "Finished turn · awaiting next instruction".into(),
        ),
        _ => (
            TaskStatus::Running,
            TaskSeverity::Info,
            event.to_lowercase(),
            format!("Event: {event}"),
        ),
    };

    let existing = state.tasks.get(&task_id).map(|e| e.value().clone());
    let started_at = existing
        .as_ref()
        .and_then(|e| e.started_at)
        .or_else(|| Some(now_ms()));

    let mut tags = vec!["agent".into(), "claude".into()];
    if !project.is_empty() {
        tags.push(format!("repo:{project}"));
    }

    let mut metrics = vec![MetricKv {
        label: "Event".into(),
        value: event.into(),
        unit: None,
        tone: Some(match status {
            TaskStatus::WaitingInput => "warn",
            TaskStatus::Failed => "danger",
            TaskStatus::Running => "ok",
            _ => "neutral",
        }
        .into()),
    }];
    if let Some(t) = tool_name {
        metrics.push(MetricKv {
            label: "Tool".into(),
            value: t.into(),
            unit: None,
            tone: Some("neutral".into()),
        });
    }
    if !cwd.is_empty() {
        metrics.push(MetricKv {
            label: "CWD".into(),
            value: project.clone(),
            unit: None,
            tone: Some("neutral".into()),
        });
    }

    let task = TaskItem {
        id: task_id,
        node_id: state.node.node_id.clone(),
        source_id: "claude-code".into(),
        parent_id: existing.and_then(|e| e.parent_id),
        kind: "agent.session".into(),
        title: format!("Claude · {project}"),
        status,
        severity,
        progress: None,
        tags,
        badge,
        summary,
        metrics,
        payload: json!({
            "provider": "claude-code",
            "session_id": session_id,
            "cwd": cwd,
            "hook_event": event,
            "tool_name": tool_name,
            "notification_type": notif_type,
        }),
        raw: None,
        actions: agent_actions(),
        started_at,
        updated_at: now_ms(),
        ttl_ms: Some(4 * 60 * 60 * 1000), // 4h TTL
    };

    state.upsert_task(task);
}

/// Passive scanner reading `~/.claude/sessions/*.json` for sessions running without hooks.
pub fn poll_sessions(state: &AppState) {
    let dir = claude_sessions_dir();
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(_) => return,
    };

    let now = now_ms();
    let mut active_ids = std::collections::HashSet::new();

    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(_) => continue,
        };
        let v: Value = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(_) => continue,
        };

        let pid = v.get("pid").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        if pid == 0 || !is_pid_alive(pid) {
            continue;
        }

        let session_id = match v.get("sessionId").and_then(|x| x.as_str()) {
            Some(s) if !s.is_empty() => s,
            _ => continue,
        };

        let task_id = format!("claude-code:{session_id}");
        active_ids.insert(task_id.clone());

        let cwd = v.get("cwd").and_then(|x| x.as_str()).unwrap_or("");
        let project = basename_or(cwd, "Claude Code");
        let name = v
            .get("name")
            .and_then(|x| x.as_str())
            .filter(|s| !s.trim().is_empty());
        let raw_status = v.get("status").and_then(|x| x.as_str()).unwrap_or("idle");
        let started_at = v.get("startedAt").and_then(|x| x.as_i64());
        let updated_at = v
            .get("statusUpdatedAt")
            .or_else(|| v.get("updatedAt"))
            .and_then(|x| x.as_i64())
            .unwrap_or(now);

        // If a hook updated this session more recently (within 60s), don't overwrite richer hook state
        if let Some(existing) = state.tasks.get(&task_id) {
            let is_hook_sourced = existing
                .payload
                .get("hook_event")
                .and_then(|x| x.as_str())
                .is_some();
            if is_hook_sourced && existing.updated_at > updated_at {
                continue;
            }
        }

        let status = match raw_status.to_ascii_lowercase().as_str() {
            "busy" | "running" | "working" | "streaming" | "thinking" => TaskStatus::Running,
            "waiting" | "waiting_input" | "permission" | "needs_input" => TaskStatus::WaitingInput,
            "error" | "failed" => TaskStatus::Failed,
            _ => TaskStatus::Idle,
        };

        let title = match name {
            Some(n) => format!("Claude · {}", truncate(n, 42)),
            None => format!("Claude · {project}"),
        };

        let mut tags = vec!["agent".into(), "claude".into()];
        if !project.is_empty() {
            tags.push(format!("repo:{project}"));
        }

        let task = TaskItem {
            id: task_id,
            node_id: state.node.node_id.clone(),
            source_id: "claude-code".into(),
            parent_id: None,
            kind: "agent.session".into(),
            title,
            status,
            severity: status.default_severity(),
            progress: None,
            tags,
            badge: raw_status.to_string(),
            summary: format!("PID {pid} · {project} ({raw_status})"),
            metrics: vec![
                MetricKv {
                    label: "PID".into(),
                    value: pid.to_string(),
                    unit: None,
                    tone: Some("neutral".into()),
                },
                MetricKv {
                    label: "Project".into(),
                    value: project,
                    unit: None,
                    tone: Some("neutral".into()),
                },
                MetricKv {
                    label: "State".into(),
                    value: raw_status.into(),
                    unit: None,
                    tone: Some(if status == TaskStatus::Running { "ok" } else { "neutral" }.into()),
                },
            ],
            payload: json!({
                "provider": "claude-code",
                "session_id": session_id,
                "pid": pid,
                "cwd": cwd,
                "entrypoint": v.get("entrypoint"),
                "version": v.get("version"),
                "session_status": raw_status,
            }),
            raw: None,
            actions: vec![],
            started_at,
            updated_at,
            ttl_ms: Some(4 * 60 * 60 * 1000),
        };

        state.upsert_task(task);
    }

    // Reap dead passive sessions whose PID is no longer alive
    let stale_passive: Vec<String> = state
        .tasks
        .iter()
        .filter_map(|e| {
            let t = e.value();
            if t.source_id == "claude-code" && !active_ids.contains(&t.id) {
                if let Some(pid) = t.payload.get("pid").and_then(|x| x.as_u64()) {
                    if !is_pid_alive(pid as u32) {
                        return Some(t.id.clone());
                    }
                }
            }
            None
        })
        .collect();

    for id in stale_passive {
        state.remove_task(&id);
    }
}

fn agent_actions() -> Vec<TaskAction> {
    vec![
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
        TaskAction {
            id: "dismiss".into(),
            label: "Dismiss".into(),
            kind: "dismiss".into(),
            danger: false,
        },
    ]
}

fn claude_sessions_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("CLAUDE_CONFIG_DIR") {
        return PathBuf::from(custom).join("sessions");
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".claude")
        .join("sessions")
}

fn is_pid_alive(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        Path::new(&format!("/proc/{pid}")).exists()
    }
    #[cfg(not(target_os = "linux"))]
    {
        use sysinfo::{Pid, ProcessesToUpdate, System};
        let mut sys = System::new();
        let p = Pid::from_u32(pid);
        sys.refresh_processes(ProcessesToUpdate::Some(&[p]), true);
        sys.process(p).is_some()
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
