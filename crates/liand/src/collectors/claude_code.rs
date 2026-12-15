use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use lian_core::{
    now_ms, AgentTelemetry, DecisionOption, DecisionPrompt, MetricKv, TaskAction, TaskItem,
    TaskSeverity, TaskStatus, TerminalHint,
};
use serde_json::{json, Value};

use crate::state::AppState;

const PID_CACHE_TTL: Duration = Duration::from_secs(10);
const MAX_TAIL_READ_BYTES: u64 = 256 * 1024;
const MAX_PENDING_MUTATIONS: usize = 32;

struct PidLivenessCache {
    entries: HashMap<(u32, Option<u64>), (bool, Instant)>,
    #[cfg(not(target_os = "linux"))]
    sys: sysinfo::System,
}

impl PidLivenessCache {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            #[cfg(not(target_os = "linux"))]
            sys: sysinfo::System::new(),
        }
    }

    fn is_alive(&mut self, pid: u32, proc_start: Option<u64>) -> bool {
        if pid == 0 {
            return false;
        }
        let key = (pid, proc_start);
        let now = Instant::now();
        if let Some(&(alive, checked_at)) = self.entries.get(&key) {
            if now.duration_since(checked_at) < PID_CACHE_TTL {
                return alive;
            }
        }

        let alive = self.probe_pid(pid, proc_start);
        if self.entries.len() >= 256 {
            self.entries
                .retain(|_, (_, ts)| now.duration_since(*ts) < PID_CACHE_TTL);
            if self.entries.len() >= 256 {
                self.entries.clear();
            }
        }
        self.entries.insert(key, (alive, now));
        alive
    }

    #[cfg(target_os = "linux")]
    fn probe_pid(&mut self, pid: u32, proc_start: Option<u64>) -> bool {
        if pid > i32::MAX as u32 {
            return false;
        }
        if let Some((status, start)) = linux_process_identity(pid) {
            return !matches!(status, 'Z' | 'X')
                && proc_start.is_none_or(|expected| expected == start);
        }
        // If a start time was supplied, existence alone cannot establish identity.
        if proc_start.is_some() {
            return false;
        }
        // SAFETY: kill(pid, 0) sends no signal; it only tests whether the process exists.
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }

    #[cfg(not(target_os = "linux"))]
    fn probe_pid(&mut self, pid: u32, proc_start: Option<u64>) -> bool {
        use sysinfo::{Pid, ProcessesToUpdate};
        let p = Pid::from_u32(pid);
        self.sys
            .refresh_processes(ProcessesToUpdate::Some(&[p]), true);
        self.sys.process(p).is_some_and(|process| {
            proc_start.is_none_or(|expected| expected == process.start_time())
                && !matches!(
                    process.status(),
                    sysinfo::ProcessStatus::Zombie | sysinfo::ProcessStatus::Dead
                )
        })
    }
}

static PID_CACHE: OnceLock<Mutex<PidLivenessCache>> = OnceLock::new();

#[derive(Clone)]
struct SessionFileCursor {
    mtime: Option<SystemTime>,
    byte_offset: u64,
    skip_until_newline: bool,
    pid: u32,
    proc_start: Option<u64>,
    pid_domain: Option<String>,
    task_id: Option<String>,
    cached_task: Option<TaskItem>,
    cached_summary: Option<String>,
    cached_cwd: Option<String>,
    cached_session_id: Option<String>,
    cached_telemetry: Option<AgentTelemetry>,
    pending_mutations: Vec<(String, &'static str)>,
}

static SESSION_CURSORS: OnceLock<Mutex<HashMap<PathBuf, SessionFileCursor>>> = OnceLock::new();

fn cursors_lock() -> &'static Mutex<HashMap<PathBuf, SessionFileCursor>> {
    SESSION_CURSORS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Ingest real-time Claude Code Hook JSON payload (from `lian hook claude-code`).
pub fn ingest_hook(state: &AppState, body: Value) {
    handle_hook(state, body, None);
}

pub fn upsert_permission_request(
    state: &Arc<AppState>,
    body: &Value,
    decision_id: &str,
    expires_at: i64,
) -> String {
    let mut body = body.clone();
    body["hook_event_name"] = json!("PermissionRequest");
    handle_hook(state, body, Some((decision_id, expires_at)))
}

fn handle_hook(state: &AppState, body: Value, approval: Option<(&str, i64)>) -> String {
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
        return task_id;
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
        "PreCompact" | "PostCompact" => (
            TaskStatus::Running,
            TaskSeverity::Info,
            "compaction".into(),
            if event == "PreCompact" {
                "Compacting context…"
            } else {
                "Context compacted · continuing…"
            }
            .into(),
        ),
        "PermissionRequest" => (
            TaskStatus::WaitingInput,
            if approval.is_some() {
                TaskSeverity::Warning
            } else {
                TaskSeverity::Attention
            },
            "permission".into(),
            format!("Permission requested for {}", tool_name.unwrap_or("tool")),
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

    let hook_ts_ms = now_ms();
    state.mutate_task(&task_id, |existing| {
        if approval.is_some()
            && existing
                .as_ref()
                .and_then(|t| t.decision.as_ref())
                .is_some_and(|d| state.approvals.contains(&d.id))
        {
            return None; // Never strand an older permission waiter for the same session.
        }
        let started_at = existing
            .as_ref()
            .and_then(|e| e.started_at)
            .or(Some(hook_ts_ms));

        let mut tags = vec!["agent".into(), "claude".into()];
        if !project.is_empty() {
            tags.push(format!("repo:{project}"));
        }

        let mut metrics = vec![MetricKv {
            label: "Event".into(),
            value: event.into(),
            unit: None,
            tone: Some(
                match status {
                    TaskStatus::WaitingInput => "warn",
                    TaskStatus::Failed => "danger",
                    TaskStatus::Running => "ok",
                    _ => "neutral",
                }
                .into(),
            ),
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

        let mut telemetry = existing
            .as_ref()
            .and_then(|t| t.telemetry.clone())
            .unwrap_or_default();
        update_telemetry(&mut telemetry, &body);
        let decision = if status == TaskStatus::WaitingInput
            && matches!(event, "Notification" | "PermissionRequest")
        {
            let mut prompt = waiting_decision(&task_id, event, &body, hook_ts_ms);
            if let Some((decision_id, _)) = approval {
                prompt.id = decision_id.into();
                prompt.blocking_count = 1;
                prompt.options = [
                    ("approve", "Approve", true, false),
                    ("deny", "Deny", false, true),
                    ("focus", "Jump to terminal", false, false),
                    ("dismiss", "Handle in terminal", false, false),
                ]
                .into_iter()
                .map(|(id, label, primary, danger)| DecisionOption {
                    id: id.into(),
                    label: label.into(),
                    primary,
                    danger,
                })
                .collect();
            }
            Some(prompt)
        } else {
            None
        };
        let mut task = TaskItem {
            id: task_id.clone(),
            node_id: state.node.node_id.clone(),
            source_id: "claude-code".into(),
            parent_id: existing.as_ref().and_then(|e| e.parent_id.clone()),
            space_id: existing.as_ref().and_then(|e| e.space_id.clone()),
            artifacts: existing
                .as_ref()
                .map(|e| e.artifacts.clone())
                .unwrap_or_default(),
            decision,
            telemetry: Some(telemetry),
            context_capsule_id: existing.as_ref().and_then(|e| e.context_capsule_id.clone()),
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
                "hook_ts_ms": hook_ts_ms,
                "tool_name": tool_name,
                "notification_type": notif_type,
            }),
            raw: None,
            actions: agent_actions(),
            started_at,
            updated_at: hook_ts_ms,
            ttl_ms: Some(4 * 60 * 60 * 1000), // 4h TTL
        };

        merge_process_identity(&mut task.payload, &body, existing.as_ref());
        for key in ["transcript_path", "session_file"] {
            if let Some(value) = body
                .get(key)
                .filter(|v| !v.is_null())
                .or_else(|| existing.as_ref()?.payload.get(key))
            {
                task.payload[key] = value.clone();
            }
        }
        if let Some((_, expires_at)) = approval {
            task.payload["_meta"] =
                json!({"bidirectional_approval": true, "approval_expires_at": expires_at});
        }
        if let Some(existing) = existing.as_ref() {
            if let Some(prompt) = existing
                .decision
                .as_ref()
                .filter(|prompt| state.approvals.contains(&prompt.id))
            {
                task.decision = Some(prompt.clone());
                task.status = existing.status;
                task.severity = existing.severity;
                task.badge = existing.badge.clone();
            }
            if let Some(pending) = existing.payload.pointer("/_meta/guardrail_pending") {
                if !task.payload.get("_meta").is_some_and(Value::is_object) {
                    task.payload["_meta"] = json!({});
                }
                task.payload["_meta"]["guardrail_pending"] = pending.clone();
                if existing.tags.iter().any(|tag| tag == "guardrail:pending") {
                    task.tags.push("guardrail:pending".into());
                }
            }
        }
        let timestamp = body.get("hook_ts_ms").filter(|value| value.is_number());
        if timestamp.is_some()
            || existing
                .as_ref()
                .and_then(|task| task.payload.pointer("/_meta/guardrail_event_ts_ms"))
                .is_some()
        {
            if !task.payload.get("_meta").is_some_and(Value::is_object) {
                task.payload["_meta"] = json!({});
            }
            // Null also clears an older source clock on semantically unchanged hooks.
            task.payload["_meta"]["guardrail_event_ts_ms"] =
                timestamp.cloned().unwrap_or(Value::Null);
        }
        state.guardrails.record_hook_failure(&mut task, &body);
        Some(task)
    });
    task_id
}

/// Passive scanner reading `~/.claude/sessions/*.json` (and tailing `*.jsonl`)
/// with mtime + byte-offset cursors so unchanged files perform zero disk reads.
pub fn poll_sessions(state: &AppState) {
    let dir = claude_sessions_dir();
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(_) => {
            // Hook-only sessions still need aging if the directory is missing/replaced.
            age_hook_sessions(state);
            return;
        }
    };

    let now = now_ms();
    let mut active_ids = HashSet::new();
    let mut seen_paths = HashSet::new();

    for entry in entries.flatten() {
        let path = entry.path();
        let ext = match path.extension().and_then(|e| e.to_str()) {
            Some("json") => "json",
            Some("jsonl") => "jsonl",
            _ => continue,
        };
        seen_paths.insert(path.clone());

        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        let mtime = meta.modified().ok();
        let file_len = meta.len();

        if ext == "jsonl" {
            poll_jsonl_session(state, &path, mtime, file_len, now, &mut active_ids);
            continue;
        }

        // Fast path for unchanged `.json` session files: ZERO disk reads.
        let cached = cursors_lock()
            .lock()
            .ok()
            .and_then(|map| map.get(&path).cloned());
        if let Some(cursor) = cached {
            if cursor.mtime == mtime && cursor.byte_offset == file_len {
                if cursor.pid != 0
                    && (!local_pid_domain(state, cursor.pid_domain.as_deref())
                        || is_pid_alive(cursor.pid, cursor.proc_start))
                {
                    if let Some(ref tid) = cursor.task_id {
                        active_ids.insert(tid.clone());
                        if !state.tasks.contains_key(tid) {
                            if let Some(task) = cursor.cached_task {
                                state.upsert_collected_task(task);
                            }
                        }
                    }
                }
                continue;
            }
        }

        let text = match File::open(&path).and_then(|file| {
            let mut text = String::new();
            file.take(MAX_TAIL_READ_BYTES).read_to_string(&mut text)?;
            Ok(text)
        }) {
            Ok(t) => t,
            Err(_) => continue,
        };
        let v: Value = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(_) => continue,
        };

        let pid = v
            .get("pid")
            .and_then(value_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0);
        let proc_start = v.get("procStart").and_then(value_u64);
        let pid_domain = v
            .get("pidDomain")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let session_id = match v.get("sessionId").and_then(|x| x.as_str()) {
            Some(s) if !s.is_empty() => s.to_string(),
            _ => continue,
        };
        let task_id = format!("claude-code:{session_id}");

        if pid == 0
            || (local_pid_domain(state, pid_domain.as_deref()) && !is_pid_alive(pid, proc_start))
        {
            if let Ok(mut map) = cursors_lock().lock() {
                map.insert(
                    path,
                    SessionFileCursor {
                        mtime,
                        byte_offset: file_len,
                        skip_until_newline: false,
                        pid,
                        proc_start,
                        pid_domain,
                        task_id: Some(task_id),
                        cached_task: None,
                        cached_summary: None,
                        cached_cwd: None,
                        cached_session_id: Some(session_id),
                        cached_telemetry: None,
                        pending_mutations: Vec::new(),
                    },
                );
            }
            continue;
        }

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

        // If a hook updated this session more recently, preserve richer hook state.
        let skip_overwrite = if let Some(existing) = state.tasks.get(&task_id) {
            let is_hook_sourced = existing
                .payload
                .get("hook_event")
                .and_then(|x| x.as_str())
                .is_some();
            is_hook_sourced && existing.updated_at > updated_at
        } else {
            false
        };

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

        let existing = state.tasks.get(&task_id).map(|t| t.value().clone());
        let mut telemetry = existing
            .as_ref()
            .and_then(|t| t.telemetry.clone())
            .unwrap_or_default();
        update_telemetry(&mut telemetry, &v);
        let mut task = TaskItem {
            id: task_id.clone(),
            node_id: state.node.node_id.clone(),
            source_id: "claude-code".into(),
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
            telemetry: Some(telemetry.clone()),
            context_capsule_id: existing.as_ref().and_then(|t| t.context_capsule_id.clone()),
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
                    tone: Some(
                        if status == TaskStatus::Running {
                            "ok"
                        } else {
                            "neutral"
                        }
                        .into(),
                    ),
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

        merge_process_identity(&mut task.payload, &v, existing.as_ref());
        if skip_overwrite {
            state.mutate_task(&task_id, |current| {
                let mut current = current?;
                merge_process_identity(&mut current.payload, &v, None);
                Some(current)
            });
        }
        if let Ok(mut map) = cursors_lock().lock() {
            map.insert(
                path,
                SessionFileCursor {
                    mtime,
                    byte_offset: file_len,
                    skip_until_newline: false,
                    pid,
                    proc_start: task.payload.get("procStart").and_then(value_u64),
                    pid_domain,
                    task_id: Some(task_id),
                    cached_task: Some(task.clone()),
                    cached_summary: None,
                    cached_cwd: Some(cwd.to_string()),
                    cached_session_id: Some(session_id),
                    cached_telemetry: Some(telemetry),
                    pending_mutations: Vec::new(),
                },
            );
        }

        if !skip_overwrite {
            state.upsert_collected_task(task);
        } else if let Some(telemetry) = task.telemetry.as_ref() {
            enrich_hook_telemetry(state, &task.id, telemetry);
        }
    }

    // Prune cursor entries for removed session files so memory stays bounded.
    if let Ok(mut map) = cursors_lock().lock() {
        map.retain(|p, _| seen_paths.contains(p));
    }

    // Reap dead passive sessions whose PID is no longer alive.
    let stale_passive: Vec<String> = state
        .tasks
        .iter()
        .filter_map(|e| {
            let t = e.value();
            if t.source_id == "claude-code" && t.node_id == state.node.node_id {
                if let Some(pid) = t
                    .payload
                    .get("pid")
                    .and_then(value_u64)
                    .and_then(|n| u32::try_from(n).ok())
                {
                    if local_pid_domain(state, t.payload.get("pidDomain").and_then(Value::as_str))
                        && !is_pid_alive(pid, t.payload.get("procStart").and_then(value_u64))
                    {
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
    age_hook_sessions(state);
}

/// Incrementally tail appended JSONL session logs using `(mtime, byte_offset)` cursors.
fn poll_jsonl_session(
    state: &AppState,
    path: &Path,
    mtime: Option<SystemTime>,
    file_len: u64,
    now: i64,
    active_ids: &mut HashSet<String>,
) {
    let modified_ms = mtime
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(now);

    let prev = cursors_lock()
        .lock()
        .ok()
        .and_then(|map| map.get(path).cloned());
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("session");

    // Old files need no disk reads, but their newer hook state must still age.
    let age_ms = now.saturating_sub(modified_ms);
    if age_ms > 30 * 60 * 1000 {
        let session_id = prev
            .as_ref()
            .and_then(|c| c.cached_session_id.as_deref())
            .unwrap_or(stem);
        let task_id = format!("claude-code:{session_id}");
        if preserve_and_age_hook_task(state, &task_id, modified_ms, now) {
            active_ids.insert(task_id);
        }
        return;
    }

    let mut byte_offset = prev.as_ref().map(|c| c.byte_offset).unwrap_or(0);
    let mut skip_until_newline = prev.as_ref().map(|c| c.skip_until_newline).unwrap_or(false);
    let mut cached_summary = prev.as_ref().and_then(|c| c.cached_summary.clone());
    let mut cached_cwd = prev.as_ref().and_then(|c| c.cached_cwd.clone());
    let mut cached_session_id = prev.as_ref().and_then(|c| c.cached_session_id.clone());
    let mut pending_mutations = prev
        .as_ref()
        .map(|c| c.pending_mutations.clone())
        .unwrap_or_default();
    let mut guardrail_events = Vec::new();
    let mut cached_telemetry = prev
        .as_ref()
        .and_then(|c| c.cached_telemetry.clone())
        .or_else(|| {
            state
                .tasks
                .get(&format!(
                    "claude-code:{}",
                    cached_session_id.as_deref().unwrap_or(stem)
                ))
                .and_then(|t| t.telemetry.clone())
        })
        .unwrap_or_default();
    let unchanged = prev
        .as_ref()
        .map(|c| c.mtime == mtime && c.byte_offset == file_len)
        .unwrap_or(false);

    if !unchanged {
        if file_len < byte_offset {
            byte_offset = 0;
            skip_until_newline = false;
            cached_telemetry = AgentTelemetry::default();
            pending_mutations.clear();
        }
        if let Ok(mut f) = File::open(path) {
            let (read_start, jumped_mid_file) = if !skip_until_newline
                && file_len > byte_offset
                && file_len - byte_offset > MAX_TAIL_READ_BYTES
            {
                (file_len - MAX_TAIL_READ_BYTES, true)
            } else {
                (byte_offset, false)
            };
            if f.seek(SeekFrom::Start(read_start)).is_ok() {
                let mut buf = Vec::new();
                if f.take(MAX_TAIL_READ_BYTES).read_to_end(&mut buf).is_ok() {
                    if let Some(last_nl) = buf.iter().rposition(|&b| b == b'\n') {
                        let parse_start = if jumped_mid_file || skip_until_newline {
                            buf.iter()
                                .position(|&b| b == b'\n')
                                .map(|i| i + 1)
                                .unwrap_or(buf.len())
                        } else {
                            0
                        };
                        if parse_start <= last_nl {
                            let text = String::from_utf8_lossy(&buf[parse_start..=last_nl]);
                            let mut record_offset = read_start + parse_start as u64;
                            for line in text.split_inclusive('\n') {
                                if let Ok(v) = serde_json::from_str::<Value>(line) {
                                    collect_jsonl_guardrail_events(
                                        &v,
                                        record_offset,
                                        &mut pending_mutations,
                                        &mut guardrail_events,
                                    );
                                    update_telemetry(&mut cached_telemetry, &v);
                                    if cached_session_id.is_none() {
                                        if let Some(sid) = v
                                            .get("sessionId")
                                            .or_else(|| v.get("session_id"))
                                            .and_then(|x| x.as_str())
                                            .filter(|s| !s.is_empty())
                                        {
                                            cached_session_id = Some(sid.to_string());
                                        }
                                    }
                                    if let Some(c) = v
                                        .get("cwd")
                                        .and_then(|x| x.as_str())
                                        .filter(|s| !s.is_empty())
                                    {
                                        cached_cwd = Some(c.to_string());
                                    }
                                    if let Some(msg) = v
                                        .get("message")
                                        .and_then(|m| m.get("content"))
                                        .and_then(|c| c.as_str())
                                        .or_else(|| v.get("summary").and_then(|s| s.as_str()))
                                        .filter(|s| !s.trim().is_empty())
                                    {
                                        cached_summary = Some(truncate(msg.trim(), 110));
                                    }
                                }
                                record_offset += line.len() as u64;
                            }
                        }
                        byte_offset = read_start + (last_nl as u64) + 1;
                        skip_until_newline = false;
                    } else if buf.len() == MAX_TAIL_READ_BYTES as usize {
                        // Discard an oversized record in bounded chunks, including its tail.
                        byte_offset = read_start + (buf.len() as u64);
                        skip_until_newline = true;
                    }
                    // Short reads without a newline retain the cursor until the writer flushes.
                }
            }
        }
    }

    let session_id = cached_session_id.as_deref().unwrap_or(stem);
    let task_id = format!("claude-code:{session_id}");
    let identity = state
        .tasks
        .get(&task_id)
        .map(|t| t.payload.clone())
        .unwrap_or_else(|| json!({}));
    let pid = identity
        .get("pid")
        .and_then(value_u64)
        .and_then(|n| u32::try_from(n).ok())
        .or_else(|| prev.as_ref().map(|c| c.pid))
        .unwrap_or(0);
    let proc_start = identity
        .get("procStart")
        .and_then(value_u64)
        .or_else(|| prev.as_ref().and_then(|c| c.proc_start));
    let pid_domain = identity
        .get("pidDomain")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| prev.as_ref().and_then(|c| c.pid_domain.clone()));
    active_ids.insert(task_id.clone());

    if let Ok(mut map) = cursors_lock().lock() {
        map.insert(
            path.to_path_buf(),
            SessionFileCursor {
                mtime,
                byte_offset,
                skip_until_newline,
                pid,
                proc_start,
                pid_domain: pid_domain.clone(),
                task_id: Some(task_id.clone()),
                cached_task: None,
                cached_summary: cached_summary.clone(),
                cached_cwd: cached_cwd.clone(),
                cached_session_id: cached_session_id.clone(),
                cached_telemetry: Some(cached_telemetry.clone()),
                pending_mutations,
            },
        );
    }

    if pid != 0 && local_pid_domain(state, pid_domain.as_deref()) && !is_pid_alive(pid, proc_start)
    {
        state.remove_task(&task_id);
        return;
    }

    let status = if age_ms < 25_000 {
        TaskStatus::Running
    } else if age_ms < 5 * 60 * 1000 {
        TaskStatus::WaitingInput
    } else {
        TaskStatus::Idle
    };

    let mut observed_existing = guardrail_events.is_empty();
    if !guardrail_events.is_empty() {
        observed_existing = state
            .mutate_task(&task_id, |task| {
                let mut task = task?;
                observe_jsonl_guardrail_events(state, &mut task, &guardrail_events);
                Some(task)
            })
            .is_some();
    }
    if !unchanged {
        enrich_hook_telemetry(state, &task_id, &cached_telemetry);
    }
    if preserve_and_age_hook_task(state, &task_id, modified_ms, now) {
        return;
    }
    // Preserve fresher non-hook session data, and avoid settled idle updates.
    if state
        .tasks
        .get(&task_id)
        .map(|existing| {
            existing.updated_at > modified_ms || (unchanged && existing.status == status)
        })
        .unwrap_or(false)
    {
        return;
    }

    let cwd = cached_cwd.as_deref().unwrap_or("");
    let project = basename_or(cwd, "Claude Code");
    let mut tags = vec!["agent".into(), "claude".into()];
    if !project.is_empty() {
        tags.push(format!("repo:{project}"));
    }

    let summary = cached_summary.unwrap_or_else(|| match status {
        TaskStatus::Running => format!("Session active in {project}"),
        TaskStatus::WaitingInput => format!("Awaiting input in {project}"),
        _ => format!("Session idle in {project}"),
    });

    let existing = state.tasks.get(&task_id).map(|t| t.value().clone());
    let mut task = TaskItem {
        id: task_id,
        node_id: state.node.node_id.clone(),
        source_id: "claude-code".into(),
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
        telemetry: Some(cached_telemetry),
        context_capsule_id: existing.as_ref().and_then(|t| t.context_capsule_id.clone()),
        kind: "agent.session".into(),
        title: format!("Claude · {project}"),
        status,
        severity: status.default_severity(),
        progress: None,
        tags,
        badge: status.as_str().into(),
        summary,
        metrics: vec![
            MetricKv {
                label: "Project".into(),
                value: project,
                unit: None,
                tone: Some("neutral".into()),
            },
            MetricKv {
                label: "State".into(),
                value: status.as_str().into(),
                unit: None,
                tone: Some(
                    if status == TaskStatus::Running {
                        "ok"
                    } else {
                        "neutral"
                    }
                    .into(),
                ),
            },
        ],
        payload: json!({
            "provider": "claude-code",
            "session_id": session_id,
            "cwd": cwd,
            "session_file": path.to_string_lossy(),
        }),
        raw: None,
        actions: agent_actions(),
        started_at: None,
        updated_at: modified_ms,
        ttl_ms: Some(30 * 60 * 1000),
    };

    merge_process_identity(&mut task.payload, &json!({}), existing.as_ref());
    if let Some(meta) = existing.as_ref().and_then(|t| t.payload.get("_meta")) {
        task.payload["_meta"] = meta.clone();
    }
    if observed_existing {
        state.upsert_collected_task(task);
    } else {
        state.mutate_task(&task.id.clone(), |current| {
            let mut task = current.unwrap_or(task);
            observe_jsonl_guardrail_events(state, &mut task, &guardrail_events);
            Some(task)
        });
    }
}

struct JsonlGuardrailEvent {
    event: &'static str,
    id: String,
    tool: Option<&'static str>,
    hook_ts_ms: Option<i64>,
}

fn mutating_tool(name: &str) -> Option<&'static str> {
    ["Edit", "Write", "MultiEdit", "NotebookEdit", "apply_patch"]
        .into_iter()
        .find(|tool| *tool == name)
}

/// Keep only normalized boundaries and confirmed file completions, not transcript output.
fn collect_jsonl_guardrail_events(
    record: &Value,
    offset: u64,
    pending: &mut Vec<(String, &'static str)>,
    events: &mut Vec<JsonlGuardrailEvent>,
) {
    let event = ["/hook_event_name", "/event", "/type", "/payload/type"]
        .iter()
        .filter_map(|path| record.pointer(path).and_then(Value::as_str))
        .find(|event| crate::guardrails::is_compaction_event(event));
    let record_id = || {
        ["event_id", "uuid", "id"]
            .iter()
            .find_map(|key| record.get(*key).and_then(Value::as_str))
            .map(|id| id.chars().take(256).collect())
            .unwrap_or_else(|| format!("jsonl:{offset}"))
    };
    let hook_ts_ms = || {
        record
            .get("hook_ts_ms")
            .and_then(Value::as_i64)
            .or_else(|| {
                record
                    .get("timestamp")
                    .and_then(Value::as_str)
                    .filter(|timestamp| timestamp.is_ascii())
                    .and_then(crate::cloud::parse_rfc3339_ms)
            })
    };
    if let Some(event) = event {
        let event = match event {
            "PreCompact" => "PreCompact",
            "PostCompact" => "PostCompact",
            "context.compacted" => "context.compacted",
            "compaction" => "compaction",
            _ => "compact_boundary",
        };
        events.push(JsonlGuardrailEvent {
            event,
            id: record_id(),
            tool: None,
            hook_ts_ms: hook_ts_ms(),
        });
    }
    if ["/hook_event_name", "/event", "/type", "/payload/type"]
        .iter()
        .filter_map(|path| record.pointer(path).and_then(Value::as_str))
        .any(|event| {
            matches!(
                event,
                "PostToolUse" | "tool.completed" | "tool.complete" | "tool_result"
            )
        })
    {
        let tool = ["/tool_name", "/tool", "/tool/name", "/payload/tool_name"]
            .iter()
            .find_map(|path| record.pointer(path).and_then(Value::as_str))
            .and_then(mutating_tool);
        if tool.is_some() && !jsonl_tool_failed(record, record) {
            events.push(JsonlGuardrailEvent {
                event: "PostToolUse",
                id: record_id(),
                tool,
                hook_ts_ms: hook_ts_ms(),
            });
        }
    }
    let Some(content) = record.pointer("/message/content").and_then(Value::as_array) else {
        return;
    };
    for block in content {
        match block.get("type").and_then(Value::as_str) {
            Some("tool_use") => {
                let Some(tool) = block
                    .get("name")
                    .and_then(Value::as_str)
                    .and_then(mutating_tool)
                else {
                    continue;
                };
                let Some(id) = block
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|id| id.len() <= 256)
                else {
                    continue;
                };
                pending.retain(|(existing, _)| existing != id);
                if pending.len() == MAX_PENDING_MUTATIONS {
                    pending.remove(0);
                }
                pending.push((id.into(), tool));
            }
            Some("tool_result") => {
                let Some(id) = block.get("tool_use_id").and_then(Value::as_str) else {
                    continue;
                };
                let Some(index) = pending.iter().position(|(pending_id, _)| pending_id == id)
                else {
                    continue;
                };
                let (_, tool) = pending.remove(index);
                if !jsonl_tool_failed(record, block) {
                    events.push(JsonlGuardrailEvent {
                        event: "PostToolUse",
                        id: id.into(),
                        tool: Some(tool),
                        hook_ts_ms: hook_ts_ms(),
                    });
                }
            }
            _ => {}
        }
    }
}

fn jsonl_tool_failed(record: &Value, block: &Value) -> bool {
    [
        record,
        block,
        &record["toolUseResult"],
        &record["tool_response"],
    ]
    .into_iter()
    .any(|value| {
        value.get("is_error").and_then(Value::as_bool) == Some(true)
            || value.get("error").is_some_and(|error| {
                !error.is_null() && error != &Value::Bool(false) && error != ""
            })
            || value
                .get("exit_code")
                .and_then(Value::as_i64)
                .is_some_and(|code| code != 0)
    })
}

fn observe_jsonl_guardrail_events(
    state: &AppState,
    task: &mut TaskItem,
    events: &[JsonlGuardrailEvent],
) {
    for event in events {
        let body = json!({"hook_event_name": event.event, "event_id": event.id,
            "tool_name": event.tool, "hook_ts_ms": event.hook_ts_ms});
        // A successful transcript completion advances progress even after an older failed hook.
        let failed = event.tool.is_some() && task.status == TaskStatus::Failed;
        if failed {
            task.status = TaskStatus::Running;
        }
        state.guardrails.observe_hook(task, &body);
        if failed && task.status == TaskStatus::Running {
            task.status = TaskStatus::Failed;
        }
    }
}

/// Preserve richer hook data, but let stalled running/waiting sessions settle.
fn preserve_and_age_hook_task(
    state: &AppState,
    task_id: &str,
    jsonl_mtime_ms: i64,
    now: i64,
) -> bool {
    let mut aged_task = {
        let Some(existing) = state.tasks.get(task_id) else {
            return false;
        };
        if existing
            .payload
            .get("hook_event")
            .and_then(Value::as_str)
            .is_none()
        {
            return false;
        }
        let hook_ts_ms = existing
            .payload
            .get("hook_ts_ms")
            .and_then(Value::as_i64)
            .unwrap_or(existing.updated_at);
        if hook_ts_ms <= jsonl_mtime_ms {
            return false;
        }
        let latest_activity_ms = jsonl_mtime_ms.max(hook_ts_ms);
        let age_ms = now.saturating_sub(latest_activity_ms);
        let status = match existing.status {
            TaskStatus::Running | TaskStatus::WaitingInput if age_ms >= 5 * 60 * 1000 => {
                TaskStatus::Idle
            }
            TaskStatus::Running if age_ms >= 25_000 => TaskStatus::WaitingInput,
            _ => return true,
        };
        let mut task = existing.value().clone();
        task.status = status;
        task.severity = status.default_severity();
        task.badge = status.as_str().into();
        if status == TaskStatus::Idle {
            task.decision = None;
        }
        // Keep the activity clock stable: aging is not new session activity.
        task.payload["hook_ts_ms"] = json!(hook_ts_ms);
        task.updated_at = latest_activity_ms;
        task
    };
    for metric in &mut aged_task.metrics {
        if metric.label == "Event" || metric.label == "State" {
            metric.tone = Some(
                if aged_task.status == TaskStatus::WaitingInput {
                    "warn"
                } else {
                    "neutral"
                }
                .into(),
            );
            if metric.label == "State" {
                metric.value = aged_task.status.as_str().into();
            }
        }
    }
    state.upsert_collected_task(aged_task);
    true
}

/// Add transcript usage to richer hook state without changing its status or activity clock.
pub(super) fn enrich_hook_telemetry(state: &AppState, task_id: &str, parsed: &AgentTelemetry) {
    let Some(mut task) = state
        .tasks
        .get(task_id)
        .filter(|t| t.payload.get("hook_event").is_some() || t.payload.get("event_type").is_some())
        .map(|t| t.value().clone())
    else {
        return;
    };
    let mut telemetry = parsed.clone();
    if let Some(existing) = task.telemetry.as_ref() {
        telemetry.current_tool = existing.current_tool.clone();
        telemetry.model = telemetry.model.or_else(|| existing.model.clone());
        telemetry.context_used_tokens = telemetry
            .context_used_tokens
            .or(existing.context_used_tokens);
        telemetry.context_max_tokens = telemetry.context_max_tokens.or(existing.context_max_tokens);
        telemetry.tool_catalog_tokens = telemetry
            .tool_catalog_tokens
            .or(existing.tool_catalog_tokens);
        telemetry.tool_count = telemetry.tool_count.or(existing.tool_count);
        telemetry.cost_usd = telemetry.cost_usd.or(existing.cost_usd);
        telemetry.cache_hit_ratio = telemetry.cache_hit_ratio.or(existing.cache_hit_ratio);
        telemetry.cwd = existing.cwd.clone().or(telemetry.cwd);
        telemetry.git_branch = existing.git_branch.clone().or(telemetry.git_branch);
        if let Some(hint) = existing.terminal_hint.as_ref() {
            let parsed_hint = telemetry
                .terminal_hint
                .get_or_insert_with(TerminalHint::default);
            parsed_hint.pid = hint.pid.or(parsed_hint.pid);
            parsed_hint.app = hint.app.clone().or_else(|| parsed_hint.app.clone());
            parsed_hint.tmux_pane = hint
                .tmux_pane
                .clone()
                .or_else(|| parsed_hint.tmux_pane.clone());
            parsed_hint.zellij_session = hint
                .zellij_session
                .clone()
                .or_else(|| parsed_hint.zellij_session.clone());
            parsed_hint.window_id = hint
                .window_id
                .clone()
                .or_else(|| parsed_hint.window_id.clone());
            parsed_hint.cwd = hint.cwd.clone().or_else(|| parsed_hint.cwd.clone());
            for (target, source) in [
                (&mut parsed_hint.tty, &hint.tty),
                (&mut parsed_hint.wt_session, &hint.wt_session),
                (&mut parsed_hint.iterm_session_id, &hint.iterm_session_id),
                (&mut parsed_hint.wezterm_pane, &hint.wezterm_pane),
                (&mut parsed_hint.kitty_window_id, &hint.kitty_window_id),
                (&mut parsed_hint.wsl_distro, &hint.wsl_distro),
            ] {
                if source.as_ref().is_some_and(|s| !s.trim().is_empty()) {
                    *target = source.clone();
                }
            }
        }
    }
    if task.telemetry.as_ref() != Some(&telemetry) {
        task.telemetry = Some(telemetry);
        state.upsert_collected_task(task);
    }
}

/// Shared by both bounded JSONL readers and hooks. Only inspect the record already in memory;
/// never spawn a process or revisit a transcript to obtain telemetry.
pub(super) fn update_telemetry(telemetry: &mut AgentTelemetry, record: &Value) {
    let string_at = |paths: &[&str]| -> Option<String> {
        paths.iter().find_map(|path| {
            record
                .pointer(path)
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
        })
    };
    let number_at = |paths: &[&str]| -> Option<u64> {
        paths
            .iter()
            .find_map(|path| record.pointer(path).and_then(Value::as_u64))
    };
    if let Some(model) = string_at(&[
        "/telemetry/model",
        "/model",
        "/message/model",
        "/payload/model",
        "/metadata/model",
    ]) {
        if telemetry.model.as_ref() != Some(&model) {
            telemetry.context_max_tokens = model_context_window(&model);
        }
        telemetry.model = Some(model);
    }
    if let Some(tokens) = number_at(&[
        "/telemetry/context_max_tokens",
        "/context_max_tokens",
        "/context_window",
        "/payload/model_context_window",
        "/payload/info/model_context_window",
        "/payload/context_window",
    ]) {
        telemetry.context_max_tokens = Some(tokens);
    }
    if let Some(tokens) = number_at(&["/telemetry/context_used_tokens", "/context_used_tokens"]) {
        telemetry.context_used_tokens = Some(tokens);
    }
    if let Some(tokens) = number_at(&[
        "/tool_catalog_tokens",
        "/mcp_tool_tokens",
        "/telemetry/tool_catalog_tokens",
        "/payload/tool_catalog_tokens",
        "/message/tool_catalog_tokens",
    ]) {
        telemetry.tool_catalog_tokens = Some(tokens);
    }
    if let Some(count) = number_at(&[
        "/tool_count",
        "/telemetry/tool_count",
        "/payload/tool_count",
        "/message/tool_count",
    ])
    .or_else(|| {
        ["/tools", "/payload/tools", "/message/tools"]
            .iter()
            .find_map(|path| {
                record
                    .pointer(path)?
                    .as_array()
                    .map(|tools| tools.len() as u64)
            })
    })
    .and_then(|count| u32::try_from(count).ok())
    {
        telemetry.tool_count = Some(count);
    }
    // Codex publishes both cumulative usage (for billing) and last-request usage (for context).
    let usage = [
        "/usage",
        "/message/usage",
        "/payload/usage",
        "/payload/info/last_token_usage",
        "/info/last_token_usage",
        "/payload/token_usage",
        "/token_usage",
    ]
    .iter()
    .find_map(|path| record.pointer(path).filter(|v| v.is_object()));
    if let Some(usage) = usage {
        let input = usage.get("input_tokens").and_then(Value::as_u64);
        let cache_read = usage.get("cache_read_input_tokens").and_then(Value::as_u64);
        let cached = cache_read
            .or_else(|| usage.get("cached_input_tokens").and_then(Value::as_u64))
            .or_else(|| {
                usage
                    .pointer("/input_tokens_details/cached_tokens")
                    .and_then(Value::as_u64)
            });
        let creation = usage
            .get("cache_creation_input_tokens")
            .and_then(Value::as_u64);
        let total = if cache_read.is_some() || creation.is_some() {
            input.map(|n| {
                n.saturating_add(cache_read.unwrap_or(0))
                    .saturating_add(creation.unwrap_or(0))
            })
        } else {
            usage.get("total_tokens").and_then(Value::as_u64).or(input)
        };
        if let Some(total) = total {
            telemetry.context_used_tokens = Some(total);
        }
        if let Some(input) = input {
            let denominator = input
                .saturating_add(cache_read.unwrap_or(0))
                .saturating_add(creation.unwrap_or(0));
            telemetry.cache_hit_ratio = Some(if denominator == 0 {
                0.0
            } else {
                (cached.unwrap_or(0) as f64 / denominator as f64).clamp(0.0, 1.0) as f32
            });
        }
        let billing_usage = record
            .pointer("/payload/info/total_token_usage")
            .or_else(|| record.pointer("/info/total_token_usage"))
            .unwrap_or(usage);
        if let Some(cost) = estimate_usage_cost(telemetry.model.as_deref(), billing_usage) {
            telemetry.cost_usd = Some(cost);
        }
    }
    if let Some(cost) = [
        "/telemetry/cost_usd",
        "/cost_usd",
        "/total_cost_usd",
        "/usage/cost_usd",
    ]
    .iter()
    .find_map(|path| record.pointer(path).and_then(Value::as_f64))
    .filter(|v| v.is_finite() && *v >= 0.0)
    {
        telemetry.cost_usd = Some(cost);
    }
    if let Some(ratio) = ["/telemetry/cache_hit_ratio", "/cache_hit_ratio"]
        .iter()
        .find_map(|path| record.pointer(path).and_then(Value::as_f64))
        .filter(|v| v.is_finite())
    {
        telemetry.cache_hit_ratio = Some(ratio.clamp(0.0, 1.0) as f32);
    }
    let event = record
        .get("hook_event_name")
        .or_else(|| record.get("event"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let item_type = record
        .pointer("/payload/type")
        .or_else(|| record.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if matches!(
        event,
        "PostToolUse" | "PostToolUseFailure" | "UserPromptSubmit" | "Stop" | "SessionStart"
    ) || matches!(
        item_type,
        "function_call_output" | "task_complete" | "turn.completed" | "agent-turn-complete"
    ) {
        telemetry.current_tool = None;
    } else if let Some(tool) = string_at(&[
        "/telemetry/current_tool",
        "/current_tool",
        "/tool_name",
        "/payload/tool_name",
    ]) {
        telemetry.current_tool = Some(tool);
    } else if matches!(item_type, "function_call" | "custom_tool_call") {
        telemetry.current_tool = string_at(&["/payload/name", "/name"]);
    } else if let Some(content) = record.pointer("/message/content").and_then(Value::as_array) {
        // Claude assistant records carry tool_use blocks rather than a flat tool name.
        if let Some(tool) = content
            .iter()
            .rev()
            .find(|v| v.get("type").and_then(Value::as_str) == Some("tool_use"))
        {
            telemetry.current_tool = tool.get("name").and_then(Value::as_str).map(str::to_owned);
        } else if record.get("type").and_then(Value::as_str) == Some("assistant") {
            telemetry.current_tool = None;
        }
    }
    if let Some(cwd) = string_at(&[
        "/telemetry/cwd",
        "/cwd",
        "/payload/cwd",
        "/metadata/cwd",
        "/terminal_hint/cwd",
        "/telemetry/terminal_hint/cwd",
        "/payload/terminal_hint/cwd",
    ]) {
        if telemetry.cwd.as_ref() != Some(&cwd) {
            telemetry.git_branch = read_git_branch(&cwd);
            telemetry.cwd = Some(cwd);
        }
    }
    if let Some(branch) = string_at(&[
        "/telemetry/git_branch",
        "/git_branch",
        "/gitBranch",
        "/payload/git_branch",
        "/payload/git/branch",
        "/metadata/git_branch",
    ]) {
        telemetry.git_branch = Some(branch);
    }
    let hint = telemetry
        .terminal_hint
        .get_or_insert_with(TerminalHint::default);
    if let Some(pid) = number_at(&[
        "/telemetry/terminal_hint/pid",
        "/terminal_hint/pid",
        "/payload/terminal_hint/pid",
        "/terminal/pid",
        "/pid",
        "/process_id",
        "/payload/pid",
        "/metadata/pid",
    ])
    .and_then(|v| u32::try_from(v).ok())
    .filter(|v| *v != 0)
    {
        hint.pid = Some(pid);
    }
    macro_rules! hint_string {
        ($field:ident, $($path:literal),+ $(,)?) => {
            if let Some(value) = string_at(&[$($path),+]) { hint.$field = Some(value); }
        };
    }
    // Environment values must come from the agent's payload, not the daemon's own terminal.
    hint_string!(
        app,
        "/telemetry/terminal_hint/app",
        "/terminal_hint/app",
        "/payload/terminal_hint/app",
        "/terminal/app",
        "/terminal_app",
        "/app",
        "/payload/terminal_app",
        "/metadata/terminal_app",
        "/term_program",
        "/TERM_PROGRAM",
        "/env/TERM_PROGRAM",
        "/environment/TERM_PROGRAM"
    );
    hint_string!(
        tmux_pane,
        "/telemetry/terminal_hint/tmux_pane",
        "/terminal_hint/tmux_pane",
        "/payload/terminal_hint/tmux_pane",
        "/tmux_pane",
        "/payload/tmux_pane",
        "/metadata/tmux_pane",
        "/TMUX_PANE",
        "/env/TMUX_PANE",
        "/environment/TMUX_PANE"
    );
    hint_string!(
        zellij_session,
        "/telemetry/terminal_hint/zellij_session",
        "/terminal_hint/zellij_session",
        "/payload/terminal_hint/zellij_session",
        "/zellij_session",
        "/payload/zellij_session",
        "/metadata/zellij_session",
        "/ZELLIJ_SESSION_NAME",
        "/env/ZELLIJ_SESSION_NAME",
        "/environment/ZELLIJ_SESSION_NAME"
    );
    hint_string!(
        window_id,
        "/telemetry/terminal_hint/window_id",
        "/terminal_hint/window_id",
        "/payload/terminal_hint/window_id",
        "/window_id",
        "/payload/window_id",
        "/metadata/window_id",
        "/WINDOWID",
        "/env/WINDOWID",
        "/environment/WINDOWID"
    );
    for (target, field, env) in [
        (&mut hint.tty, "tty", "TTY"),
        (&mut hint.wt_session, "wt_session", "WT_SESSION"),
        (
            &mut hint.iterm_session_id,
            "iterm_session_id",
            "ITERM_SESSION_ID",
        ),
        (&mut hint.wezterm_pane, "wezterm_pane", "WEZTERM_PANE"),
        (
            &mut hint.kitty_window_id,
            "kitty_window_id",
            "KITTY_WINDOW_ID",
        ),
        (&mut hint.wsl_distro, "wsl_distro", "WSL_DISTRO_NAME"),
    ] {
        if let Some(value) = terminal_hint_string(record, field, env) {
            *target = Some(value);
        }
    }
    hint.cwd = telemetry.cwd.clone().or_else(|| hint.cwd.clone());
}

fn terminal_hint_string(record: &Value, field: &str, env: &str) -> Option<String> {
    for scope in [
        "/telemetry/terminal_hint",
        "/terminal_hint",
        "/payload/terminal_hint",
        "/terminal",
        "",
        "/payload",
        "/metadata",
        "/env",
        "/environment",
        "/payload/env",
        "/payload/environment",
    ] {
        if let Some(value) = record
            .pointer(scope)
            .and_then(|v| v.get(field).or_else(|| v.get(env)))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            return Some(value.into());
        }
    }
    None
}

pub(crate) fn model_context_window(model: &str) -> Option<u64> {
    let model = model.to_ascii_lowercase();
    if model.contains("gemini") || model.contains("[1m]") {
        Some(1_000_000)
    } else if model.contains("claude") {
        Some(if model.contains("[1m]") {
            1_000_000
        } else {
            200_000
        })
    } else if model.contains("codex") || model.contains("gpt-6") || model.contains("gpt-5.") {
        Some(400_000)
    } else if model.contains("gpt-5") {
        Some(200_000)
    } else {
        None
    }
}

fn estimate_usage_cost(model: Option<&str>, usage: &Value) -> Option<f64> {
    let input = usage.get("input_tokens").and_then(Value::as_u64)? as f64;
    let output = usage
        .get("output_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0) as f64;
    let read = usage.get("cache_read_input_tokens").and_then(Value::as_u64);
    let cached = read
        .or_else(|| usage.get("cached_input_tokens").and_then(Value::as_u64))
        .or_else(|| {
            usage
                .pointer("/input_tokens_details/cached_tokens")
                .and_then(Value::as_u64)
        })
        .unwrap_or(0) as f64;
    let creation = usage
        .get("cache_creation_input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0) as f64;
    let model = model?.to_ascii_lowercase();
    // Offline estimates per usage snapshot, not an invoice. Explicit reported costs take precedence.
    let (input_rate, output_rate) = if model.contains("haiku") {
        (1.0, 5.0)
    } else if model.contains("sonnet-5") {
        (2.0, 10.0)
    } else if model.contains("sonnet") {
        (3.0, 15.0)
    } else if model.contains("opus-5-5") {
        (4.0, 20.0)
    } else if model.contains("claude") {
        (5.0, 25.0)
    } else if model.contains("gpt-5.4") {
        (2.5, 15.0)
    } else if model.contains("gpt-5") || model.contains("gpt-6") || model.contains("codex") {
        (1.25, 10.0)
    } else {
        return None;
    };
    // Claude's input_tokens excludes cache tokens; Codex's includes cached_input_tokens.
    let uncached = if read.is_some() || creation > 0.0 {
        input
    } else {
        (input - cached).max(0.0)
    };
    Some(
        (uncached * input_rate
            + cached * input_rate * 0.1
            + creation * input_rate * 1.25
            + output * output_rate)
            / 1_000_000.0,
    )
}

fn read_git_branch(cwd: &str) -> Option<String> {
    // One lookup when cwd changes; support nested workspaces and worktree .git indirection.
    for directory in Path::new(cwd).ancestors().take(32) {
        let git = directory.join(".git");
        let git_dir = if git.is_file() {
            let text = read_small_file(&git)?;
            let target = text.trim().strip_prefix("gitdir:")?.trim();
            directory.join(target)
        } else if git.is_dir() {
            git
        } else {
            continue;
        };
        let head = read_small_file(&git_dir.join("HEAD"))?;
        let head = head.trim();
        return Some(
            head.strip_prefix("ref: refs/heads/")
                .unwrap_or(head)
                .to_string(),
        );
    }
    None
}

fn read_small_file(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut text = String::new();
    file.take(4096).read_to_string(&mut text).ok()?;
    Some(text)
}

fn waiting_decision(task_id: &str, event: &str, body: &Value, now: i64) -> DecisionPrompt {
    let tool = body
        .get("tool_name")
        .and_then(Value::as_str)
        .unwrap_or("the requested tool");
    let question = if event == "PermissionRequest" {
        format!("Allow {} in this session?", truncate(tool, 64))
    } else {
        body.get("message")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(|s| truncate(s, 160))
            .unwrap_or_else(|| "Claude Code needs your input. Open the terminal?".into())
    };
    let evidence = body
        .get("message")
        .and_then(Value::as_str)
        .or_else(|| body.pointer("/tool_input/command").and_then(Value::as_str))
        .or_else(|| {
            body.pointer("/tool_input/file_path")
                .and_then(Value::as_str)
        })
        .map(|s| truncate(s, 240))
        .unwrap_or_else(|| format!("{event} · {tool}"));
    DecisionPrompt {
        id: format!("{task_id}:decision"),
        question,
        evidence,
        evidence_image: None,
        options: vec![
            DecisionOption {
                id: "focus".into(),
                label: "Jump to terminal".into(),
                primary: true,
                danger: false,
            },
            DecisionOption {
                id: "dismiss".into(),
                label: "Dismiss".into(),
                primary: false,
                danger: false,
            },
        ],
        blocking_count: 0,
        created_at: now,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn hook_preserves_process_identity_and_rejects_pid_reuse() {
        use crate::spaces::tests::{TestState, TEST_ENV};
        let _env = TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let fixture = TestState::new();
        let pid = std::process::id();
        let (_, start) = linux_process_identity(pid).unwrap();
        ingest_hook(
            &fixture.state,
            json!({"session_id": "identity", "hook_event_name": "SessionStart", "pid": pid, "procStart": start, "pidDomain": "linux"}),
        );
        ingest_hook(
            &fixture.state,
            json!({"session_id": "identity", "hook_event_name": "UserPromptSubmit"}),
        );
        {
            let task = fixture.state.tasks.get("claude-code:identity").unwrap();
            assert_eq!(task.payload["pid"], pid);
            assert_eq!(task.payload["procStart"], start);
            assert_eq!(task.payload["pidDomain"], "linux");
        }
        assert!(is_pid_alive(pid, Some(start)));
        assert!(!is_pid_alive(pid, Some(start + 1)));
        fixture.state.mutate_task("claude-code:identity", |task| {
            let mut task = task?;
            task.payload["procStart"] = json!(start + 1);
            Some(task)
        });
        age_hook_sessions(&fixture.state);
        assert!(!fixture.state.tasks.contains_key("claude-code:identity"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn incremental_jsonl_guardrails_preserve_native_decisions_and_file_progress() {
        use crate::approvals::ApprovalVerdict;
        use crate::spaces::tests::{TestState, TEST_ENV};
        use std::io::Write;

        let _env = TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let fixture = TestState::new();
        let path = lian_core::data_dir().join("incremental.jsonl");
        let task_id = "claude-code:incremental";
        let poll = || {
            let meta = path.metadata().unwrap();
            poll_jsonl_session(
                &fixture.state,
                &path,
                meta.modified().ok(),
                meta.len(),
                now_ms(),
                &mut HashSet::new(),
            );
        };
        let append = |records: &[Value]| {
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .unwrap();
            for record in records {
                writeln!(file, "{record}").unwrap();
            }
        };
        let compact = |id: &str| json!({"type": "system", "sessionId": "incremental", "payload": {"type": "compact_boundary"}, "uuid": id});
        let historical = |id, timestamp| {
            let mut record = compact(id);
            record["timestamp"] = json!(timestamp);
            record
        };
        let mut future = compact("future");
        future["hook_ts_ms"] = json!(now_ms() + 3_600_000);
        append(&[
            historical("old-1", "1970-01-01T00:00:00Z"),
            historical("old-2", "1970-01-01T00:20:00Z"),
            historical("old-3", "1970-01-01T00:40:00Z"),
            future,
        ]);
        poll(); // Recent file mtime must not turn old source events into recent compactions.
        assert!(fixture.state.tasks.get(task_id).unwrap().decision.is_none());
        append(&[
            compact("c1"),
            compact("c2"),
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "edit-1", "name": "Edit"}]}}),
        ]);
        poll();
        poll(); // An unchanged file must not replay either compaction.
        assert!(fixture.state.tasks.get(task_id).unwrap().decision.is_none());
        append(&[
            json!({"type": "user", "hook_ts_ms": now_ms(), "message": {"content": [{"type": "tool_result", "tool_use_id": "edit-1", "is_error": false}]}}),
            compact("c3"),
            compact("c4"),
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "write-1", "name": "Write"}]}}),
        ]);
        poll();
        assert!(fixture.state.tasks.get(task_id).unwrap().decision.is_none());
        append(&[
            json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "write-1", "is_error": false}]}}),
            compact("c5"),
            compact("c6"),
        ]);
        poll();
        assert!(fixture.state.tasks.get(task_id).unwrap().decision.is_none());

        let (_rx, _guard) = fixture
            .state
            .approvals
            .register(
                "perm:incremental".into(),
                task_id.into(),
                Duration::from_secs(30),
            )
            .unwrap();
        fixture.state.mutate_task(task_id, |task| {
            let mut task = task?;
            task.decision = Some(waiting_decision(
                "perm",
                "PermissionRequest",
                &json!({}),
                now_ms(),
            ));
            task.decision.as_mut().unwrap().id = "perm:incremental".into();
            task.status = TaskStatus::WaitingInput;
            task.payload["_meta"]["bidirectional_approval"] = json!(true);
            Some(task)
        });
        append(&[compact("c7")]);
        poll();
        let pending = {
            let task = fixture.state.tasks.get(task_id).unwrap();
            assert_eq!(task.decision.as_ref().unwrap().id, "perm:incremental");
            let pending = task
                .payload
                .pointer("/_meta/guardrail_pending")
                .unwrap()
                .clone();
            assert!(pending["decision"]["evidence"]
                .as_str()
                .unwrap()
                .starts_with("3 compactions"));
            pending
        };
        poll();
        assert_eq!(
            fixture.state.tasks.get(task_id).unwrap().payload["_meta"]["guardrail_pending"],
            pending
        );
        fixture
            .state
            .approvals
            .resolve("perm:incremental", ApprovalVerdict::FallbackTerminal);
        fixture.state.mutate_task(task_id, |task| {
            let mut task = task?;
            task.decision = None;
            task.payload["_meta"]["decision_resolution"] = json!("fallback_terminal");
            Some(task)
        });
        assert!(fixture
            .state
            .tasks
            .get(task_id)
            .unwrap()
            .decision
            .as_ref()
            .unwrap()
            .id
            .starts_with("guardrail:compaction_churn:"));

        let mut pending = Vec::new();
        let mut events = Vec::new();
        collect_jsonl_guardrail_events(
            &json!({"message": {"content": [{"type": "tool_use", "id": "failed-edit", "name": "Edit"}]}}),
            0,
            &mut pending,
            &mut events,
        );
        collect_jsonl_guardrail_events(
            &json!({"message": {"content": [{"type": "tool_result", "tool_use_id": "failed-edit", "is_error": true}]}}),
            1,
            &mut pending,
            &mut events,
        );
        assert!(events.is_empty() && pending.is_empty());
        collect_jsonl_guardrail_events(
            &json!({"type": "compact_boundary", "timestamp": "2026-12-14T12:00:00+中x"}),
            2,
            &mut pending,
            &mut events,
        );
        assert_eq!(events.len(), 1);
        assert!(events[0].hook_ts_ms.is_none()); // Invalid/non-ASCII dates retain legacy receive time.

        ingest_hook(
            &fixture.state,
            json!({"session_id": "hook-blocker", "hook_event_name": "SessionStart"}),
        );
        let (_rx, _guard) = fixture
            .state
            .approvals
            .register(
                "perm:hook-blocker".into(),
                "claude-code:hook-blocker".into(),
                Duration::from_secs(30),
            )
            .unwrap();
        fixture
            .state
            .mutate_task("claude-code:hook-blocker", |task| {
                let mut task = task?;
                task.decision = Some(waiting_decision(
                    "perm",
                    "PermissionRequest",
                    &json!({}),
                    now_ms(),
                ));
                task.decision.as_mut().unwrap().id = "perm:hook-blocker".into();
                task.status = TaskStatus::WaitingInput;
                Some(task)
            });
        let hook_write_at = now_ms();
        ingest_hook(
            &fixture.state,
            json!({"session_id": "hook-blocker", "hook_event_name": "PostToolUse", "tool_name": "Write", "event_id": "write-current", "hook_ts_ms": hook_write_at}),
        );
        let apply = |events: &[JsonlGuardrailEvent]| {
            fixture
                .state
                .mutate_task("claude-code:hook-blocker", |task| {
                    let mut task = task?;
                    observe_jsonl_guardrail_events(&fixture.state, &mut task, events);
                    Some(task)
                })
                .unwrap();
        };
        events.clear();
        for id in 0..3 {
            collect_jsonl_guardrail_events(
                &json!({"type": "compact_boundary", "event_id": format!("backfill-{id}"), "hook_ts_ms": hook_write_at - id * 1_000}),
                id as u64,
                &mut pending,
                &mut events,
            );
        }
        apply(&events);
        assert!(fixture
            .state
            .tasks
            .get("claude-code:hook-blocker")
            .unwrap()
            .payload
            .pointer("/_meta/guardrail_pending")
            .is_none());
        events.clear();
        collect_jsonl_guardrail_events(
            &json!({"type": "compact_boundary", "event_id": "after-native-write"}),
            3,
            &mut pending,
            &mut events,
        );
        apply(&events);
        events.clear();
        collect_jsonl_guardrail_events(
            &json!({"hook_event_name": "PostToolUse", "tool_name": "Edit", "event_id": "late-jsonl-edit", "hook_ts_ms": hook_write_at - 1_000}),
            4,
            &mut pending,
            &mut events,
        );
        apply(&events);
        let mut snapshot = fixture
            .state
            .tasks
            .get("claude-code:hook-blocker")
            .unwrap()
            .value()
            .clone();
        assert_eq!(snapshot.payload["hook_event"], "PostToolUse");
        assert_eq!(snapshot.payload["tool_name"], "Write");
        assert!(snapshot
            .payload
            .pointer("/_meta/guardrail_mutation_seen")
            .is_some());
        fixture.state.guardrails.evaluate_task(&mut snapshot); // Do not replay the old native Write after JSONL progress.
        for id in 0..2 {
            ingest_hook(
                &fixture.state,
                json!({"session_id": "hook-blocker", "hook_event_name": "PreCompact", "event_id": id.to_string()}),
            );
        }
        let task = fixture.state.tasks.get("claude-code:hook-blocker").unwrap();
        assert_eq!(task.decision.as_ref().unwrap().id, "perm:hook-blocker");
        assert!(task
            .payload
            .pointer("/_meta/guardrail_pending/decision/id")
            .unwrap()
            .as_str()
            .unwrap()
            .starts_with("guardrail:compaction_churn:"));
        drop(task);

        let now = now_ms();
        for (session, timestamp) in [
            ("hook-stale-progress", now - 1_200_000),
            ("hook-future-progress", now + 3_600_000),
        ] {
            for id in 0..2 {
                ingest_hook(
                    &fixture.state,
                    json!({"session_id": session, "hook_event_name": "PreCompact", "event_id": id.to_string(), "hook_ts_ms": now - id * 1_000}),
                );
            }
            ingest_hook(
                &fixture.state,
                json!({"session_id": session, "hook_event_name": "PostToolUse", "tool_name": "Edit", "event_id": "invalid-edit", "hook_ts_ms": timestamp}),
            );
            ingest_hook(
                &fixture.state,
                json!({"session_id": session, "hook_event_name": "PreCompact", "event_id": "third", "hook_ts_ms": now_ms()}),
            );
            assert!(fixture
                .state
                .tasks
                .get(&format!("claude-code:{session}"))
                .unwrap()
                .decision
                .as_ref()
                .unwrap()
                .id
                .starts_with("guardrail:compaction_churn:"));
        }
        let mut body = json!({"session_id": "source-clock", "hook_event_name": "PostToolUse", "tool_name": "Edit", "event_id": "clear-edit", "hook_ts_ms": now_ms() + 3_600_000});
        ingest_hook(&fixture.state, body.clone());
        body.as_object_mut().unwrap().remove("hook_ts_ms");
        ingest_hook(&fixture.state, body.clone());
        assert!(fixture
            .state
            .tasks
            .get("claude-code:source-clock")
            .unwrap()
            .payload
            .pointer("/_meta/guardrail_event_ts_ms")
            .and_then(Value::as_i64)
            .is_none());
        body["hook_ts_ms"] = json!(now_ms() + 3_600_000);
        ingest_hook(&fixture.state, body.clone());
        body["hook_ts_ms"] = json!("invalid");
        ingest_hook(&fixture.state, body);
        assert!(fixture
            .state
            .tasks
            .get("claude-code:source-clock")
            .unwrap()
            .payload
            .pointer("/_meta/guardrail_event_ts_ms")
            .and_then(Value::as_i64)
            .is_none());
    }

    #[test]
    fn incremental_usage_and_terminal_metadata_cover_both_providers() {
        let mut telemetry = AgentTelemetry::default();
        update_telemetry(
            &mut telemetry,
            &json!({
                "type": "assistant", "message": {
                    "model": "claude-sonnet-4-5[1m]",
                    "usage": {"input_tokens": 100, "cache_read_input_tokens": 300,
                              "cache_creation_input_tokens": 100, "output_tokens": 20},
                    "content": [{"type": "tool_use", "name": "Bash"}]
                }, "terminal_hint": {"pid": 123, "app": "ghostty", "tmux_pane": "%12"}
            }),
        );
        assert_eq!(telemetry.context_used_tokens, Some(500));
        assert_eq!(telemetry.context_max_tokens, Some(1_000_000));
        assert_eq!(telemetry.cache_hit_ratio, Some(0.6));
        assert!(telemetry.cost_usd.unwrap() > 0.0);
        assert_eq!(telemetry.current_tool.as_deref(), Some("Bash"));
        assert_eq!(
            telemetry
                .terminal_hint
                .as_ref()
                .unwrap()
                .tmux_pane
                .as_deref(),
            Some("%12")
        );
        update_telemetry(
            &mut telemetry,
            &json!({"hook_event_name": "PostToolUse", "tool_name": "Bash"}),
        );
        assert!(telemetry.current_tool.is_none());
        assert_eq!(telemetry.context_used_tokens, Some(500));

        let mut codex = AgentTelemetry::default();
        update_telemetry(
            &mut codex,
            &json!({"type": "turn_context", "payload": {"model": "gpt-5.4-codex"}}),
        );
        update_telemetry(
            &mut codex,
            &json!({"type": "event_msg", "payload": {
                "type": "token_count", "info": {
                    "last_token_usage": {"input_tokens": 800, "cached_input_tokens": 400, "output_tokens": 200, "total_tokens": 1000},
                    "total_token_usage": {"input_tokens": 1800, "cached_input_tokens": 800, "output_tokens": 400},
                    "model_context_window": 400000
                }
            }}),
        );
        assert_eq!(codex.context_used_tokens, Some(1000));
        assert_eq!(codex.context_max_tokens, Some(400000));
        assert_eq!(codex.cache_hit_ratio, Some(0.5));
        assert!(codex.cost_usd.unwrap() > 0.0);
    }
}

pub fn claude_sessions_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("CLAUDE_CONFIG_DIR") {
        return PathBuf::from(custom).join("sessions");
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".claude")
        .join("sessions")
}

fn value_u64(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

fn local_pid_domain(state: &AppState, domain: Option<&str>) -> bool {
    domain.is_none_or(|domain| {
        matches!(domain, "" | "local")
            || domain == std::env::consts::OS
            || domain == state.node.node_id
            || domain == state.node.hostname
    })
}

fn merge_process_identity(payload: &mut Value, body: &Value, existing: Option<&TaskItem>) {
    for key in ["pid", "procStart", "pidDomain"] {
        if let Some(value) = body
            .get(key)
            .or_else(|| body.pointer(&format!("/payload/{key}")))
            .filter(|value| !value.is_null())
            .or_else(|| existing?.payload.get(key).filter(|value| !value.is_null()))
        {
            payload[key] = value.clone();
        }
    }
    // Older session files supply only a PID. Capture its start time once so later
    // checks can distinguish a reused PID even if the file never changes again.
    #[cfg(target_os = "linux")]
    if payload.get("procStart").and_then(value_u64).is_none()
        && payload
            .get("pidDomain")
            .and_then(Value::as_str)
            .is_none_or(|domain| matches!(domain, "" | "local" | "linux"))
    {
        if let Some((_, start)) = payload
            .get("pid")
            .and_then(value_u64)
            .and_then(|n| u32::try_from(n).ok())
            .and_then(linux_process_identity)
        {
            payload["procStart"] = json!(start);
        }
    }
}

fn age_hook_sessions(state: &AppState) {
    let now = now_ms();
    let hooks: Vec<TaskItem> = state
        .tasks
        .iter()
        .filter(|t| {
            t.source_id == "claude-code"
                && t.node_id == state.node.node_id
                && t.payload.get("hook_event").is_some()
        })
        .map(|t| t.value().clone())
        .collect();
    for task in hooks {
        let pid = task
            .payload
            .get("pid")
            .and_then(value_u64)
            .and_then(|n| u32::try_from(n).ok());
        if let Some(pid) = pid {
            if local_pid_domain(state, task.payload.get("pidDomain").and_then(Value::as_str))
                && !is_pid_alive(pid, task.payload.get("procStart").and_then(value_u64))
            {
                state.remove_task(&task.id);
                continue;
            }
        }
        preserve_and_age_hook_task(state, &task.id, 0, now);
    }
}

#[cfg(target_os = "linux")]
fn linux_process_identity(pid: u32) -> Option<(char, u64)> {
    let mut stat = String::new();
    File::open(format!("/proc/{pid}/stat"))
        .ok()?
        .take(4096)
        .read_to_string(&mut stat)
        .ok()?;
    // comm (field 2) can contain spaces and parentheses. Fields after its final ')' are fixed.
    let mut fields = stat[stat.rfind(')')? + 1..].split_whitespace();
    let status = fields.next()?.chars().next()?;
    let start = fields.nth(18)?.parse().ok()?; // field 22: starttime in clock ticks since boot
    Some((status, start))
}

fn is_pid_alive(pid: u32, proc_start: Option<u64>) -> bool {
    let cache = PID_CACHE.get_or_init(|| Mutex::new(PidLivenessCache::new()));
    cache
        .lock()
        .map(|mut c| c.is_alive(pid, proc_start))
        .unwrap_or(false)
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
