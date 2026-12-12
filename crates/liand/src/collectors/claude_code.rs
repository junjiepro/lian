use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use lian_core::{now_ms, MetricKv, TaskAction, TaskItem, TaskSeverity, TaskStatus};
use serde_json::{json, Value};

use crate::state::AppState;

const PID_CACHE_TTL: Duration = Duration::from_secs(10);
const MAX_TAIL_READ_BYTES: u64 = 256 * 1024;

struct PidLivenessCache {
    entries: HashMap<u32, (bool, Instant)>,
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

    fn is_alive(&mut self, pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        let now = Instant::now();
        if let Some(&(alive, checked_at)) = self.entries.get(&pid) {
            if now.duration_since(checked_at) < PID_CACHE_TTL {
                return alive;
            }
        }

        let alive = self.probe_pid(pid);
        if self.entries.len() > 256 {
            self.entries
                .retain(|_, (_, ts)| now.duration_since(*ts) < Duration::from_secs(30));
        }
        self.entries.insert(pid, (alive, now));
        alive
    }

    #[cfg(target_os = "linux")]
    fn probe_pid(&mut self, pid: u32) -> bool {
        if pid > i32::MAX as u32 {
            return false;
        }
        // SAFETY: kill(pid, 0) sends no signal; it only tests whether the process exists.
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        if rc == 0 {
            return true;
        }
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }

    #[cfg(not(target_os = "linux"))]
    fn probe_pid(&mut self, pid: u32) -> bool {
        use sysinfo::{Pid, ProcessesToUpdate};
        let p = Pid::from_u32(pid);
        self.sys
            .refresh_processes(ProcessesToUpdate::Some(&[p]), true);
        self.sys.process(p).is_some()
    }
}

static PID_CACHE: OnceLock<Mutex<PidLivenessCache>> = OnceLock::new();

#[derive(Clone)]
struct SessionFileCursor {
    mtime: Option<SystemTime>,
    byte_offset: u64,
    skip_until_newline: bool,
    pid: u32,
    task_id: Option<String>,
    cached_task: Option<TaskItem>,
    cached_summary: Option<String>,
    cached_cwd: Option<String>,
    cached_session_id: Option<String>,
}

static SESSION_CURSORS: OnceLock<Mutex<HashMap<PathBuf, SessionFileCursor>>> = OnceLock::new();

fn cursors_lock() -> &'static Mutex<HashMap<PathBuf, SessionFileCursor>> {
    SESSION_CURSORS.get_or_init(|| Mutex::new(HashMap::new()))
}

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

    let hook_ts_ms = now_ms();
    let existing = state.tasks.get(&task_id).map(|e| e.value().clone());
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

    state.upsert_task(task);
}

/// Passive scanner reading `~/.claude/sessions/*.json` (and tailing `*.jsonl`)
/// with mtime + byte-offset cursors so unchanged files perform zero disk reads.
pub fn poll_sessions(state: &AppState) {
    let dir = claude_sessions_dir();
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(_) => return,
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
                if cursor.pid != 0 && is_pid_alive(cursor.pid) {
                    if let Some(ref tid) = cursor.task_id {
                        active_ids.insert(tid.clone());
                        if !state.tasks.contains_key(tid) {
                            if let Some(task) = cursor.cached_task {
                                state.upsert_task(task);
                            }
                        }
                    }
                }
                continue;
            }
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
        let session_id = match v.get("sessionId").and_then(|x| x.as_str()) {
            Some(s) if !s.is_empty() => s.to_string(),
            _ => continue,
        };
        let task_id = format!("claude-code:{session_id}");

        if pid == 0 || !is_pid_alive(pid) {
            if let Ok(mut map) = cursors_lock().lock() {
                map.insert(
                    path,
                    SessionFileCursor {
                        mtime,
                        byte_offset: file_len,
                        skip_until_newline: false,
                        pid,
                        task_id: Some(task_id),
                        cached_task: None,
                        cached_summary: None,
                        cached_cwd: None,
                        cached_session_id: Some(session_id),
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

        let task = TaskItem {
            id: task_id.clone(),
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

        if let Ok(mut map) = cursors_lock().lock() {
            map.insert(
                path,
                SessionFileCursor {
                    mtime,
                    byte_offset: file_len,
                    skip_until_newline: false,
                    pid,
                    task_id: Some(task_id),
                    cached_task: Some(task.clone()),
                    cached_summary: None,
                    cached_cwd: Some(cwd.to_string()),
                    cached_session_id: Some(session_id),
                },
            );
        }

        if !skip_overwrite {
            state.upsert_task(task);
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
    let unchanged = prev
        .as_ref()
        .map(|c| c.mtime == mtime && c.byte_offset == file_len)
        .unwrap_or(false);

    if !unchanged {
        if file_len < byte_offset {
            byte_offset = 0;
            skip_until_newline = false;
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
                            for line in text.lines() {
                                if let Ok(v) = serde_json::from_str::<Value>(line) {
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
    active_ids.insert(task_id.clone());

    if let Ok(mut map) = cursors_lock().lock() {
        map.insert(
            path.to_path_buf(),
            SessionFileCursor {
                mtime,
                byte_offset,
                skip_until_newline,
                pid: 0,
                task_id: Some(task_id.clone()),
                cached_task: None,
                cached_summary: cached_summary.clone(),
                cached_cwd: cached_cwd.clone(),
                cached_session_id: cached_session_id.clone(),
            },
        );
    }

    let status = if age_ms < 25_000 {
        TaskStatus::Running
    } else if age_ms < 5 * 60 * 1000 {
        TaskStatus::WaitingInput
    } else {
        TaskStatus::Idle
    };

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

    let task = TaskItem {
        id: task_id,
        node_id: state.node.node_id.clone(),
        source_id: "claude-code".into(),
        parent_id: None,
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

    state.upsert_task(task);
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
    state.upsert_task(aged_task);
    true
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

pub fn claude_sessions_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("CLAUDE_CONFIG_DIR") {
        return PathBuf::from(custom).join("sessions");
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".claude")
        .join("sessions")
}

fn is_pid_alive(pid: u32) -> bool {
    let cache = PID_CACHE.get_or_init(|| Mutex::new(PidLivenessCache::new()));
    cache.lock().map(|mut c| c.is_alive(pid)).unwrap_or(false)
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
