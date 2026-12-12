//! Shared bounded, read-only fallback for providers without a stable push integration.
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use lian_core::{now_ms, AgentTelemetry, TaskAction, TaskItem, TaskStatus};
use serde_json::{json, Value};

use super::claude_code::update_telemetry;
use crate::state::AppState;

const MAX_READ: u64 = 128 * 1024;
const MAX_SESSIONS: usize = 12;

pub(super) struct PassiveCollector {
    provider: &'static str,
    roots: Vec<PathBuf>,
    cursors: HashMap<PathBuf, (Option<SystemTime>, u64)>,
}

impl PassiveCollector {
    pub(super) fn new(provider: &'static str, roots: Vec<PathBuf>) -> Self {
        Self {
            provider,
            roots,
            cursors: HashMap::new(),
        }
    }

    pub(super) fn poll(&mut self, state: &AppState) {
        // Unknown providers have no SourceConfig yet; an explicit disabled source is respected.
        if state.sources.get(self.provider).is_some_and(|s| !s.enabled) {
            return;
        }
        let mut files = Vec::new();
        let mut budget = 512;
        for root in &self.roots {
            discover(root, 0, &mut budget, self.provider == "cursor", &mut files);
        }
        files.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        files.dedup_by(|a, b| a.0 == b.0);
        let mut active = HashSet::new();
        for (path, mtime, len) in files.into_iter().take(MAX_SESSIONS) {
            active.insert(path.clone());
            if self.cursors.get(&path) == Some(&(mtime, len)) {
                continue;
            }
            let modified = mtime
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|t| t.as_millis().min(i64::MAX as u128) as i64)
                .unwrap_or_else(now_ms);
            use sha2::{Digest, Sha256};
            // Common history basenames recur in different repositories.
            let fingerprint = format!("{:x}", Sha256::digest(path.as_os_str().as_encoded_bytes()));
            let fallback_id = format!("file:{}", &fingerprint[..24]);
            let result = if path.extension().is_some_and(|ext| ext == "vscdb") {
                self.read_cursor_db(state, &path, modified)
            } else {
                read_session(&path, len)
                    .map(|body| ingest(state, self.provider, body, &fallback_id, Some(modified)))
            };
            // Busy/open/read failures are retryable even without another file mutation.
            if result.is_some() {
                self.cursors.insert(path, (mtime, len));
            }
        }
        self.cursors.retain(|path, _| active.contains(path));
    }

    fn read_cursor_db(&self, state: &AppState, path: &Path, modified: i64) -> Option<()> {
        // A read-only SQLite connection may create SHM when a WAL has no live owner.
        // Never initialize the other app's sidecars; wait for Cursor to open the database.
        let wal = PathBuf::from(format!("{}-wal", path.to_string_lossy()));
        let shm = PathBuf::from(format!("{}-shm", path.to_string_lossy()));
        if wal.exists() && !shm.exists() {
            return None;
        }
        let conn = rusqlite::Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .ok()?;
        conn.busy_timeout(std::time::Duration::from_millis(25))
            .ok()?;
        let mut stmt = conn.prepare("SELECT key, value FROM ItemTable WHERE key LIKE 'composerData:%' AND length(CAST(value AS BLOB)) <= 131072 ORDER BY rowid DESC LIMIT 12").ok()?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .ok()?;
        for row in rows {
            let (key, raw) = row.ok()?;
            if raw.len() > MAX_READ as usize {
                continue;
            }
            if let Ok(body) = serde_json::from_str(&raw) {
                ingest(
                    state,
                    self.provider,
                    body,
                    key.trim_start_matches("composerData:"),
                    Some(modified),
                );
            }
        }
        Some(())
    }
}

fn discover(
    dir: &Path,
    depth: usize,
    budget: &mut usize,
    cursor: bool,
    out: &mut Vec<(PathBuf, Option<SystemTime>, u64)>,
) {
    if depth > 4 || *budget == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            // Do not inspect caches, installed dependencies, or arbitrary linked repositories.
            let name = entry.file_name();
            if !matches!(
                name.to_str(),
                Some("node_modules" | "cache" | "Cache" | "CachedData" | "logs" | ".git")
            ) {
                discover(&path, depth + 1, budget, cursor, out);
            }
        } else if kind.is_file() {
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
            let accepted = matches!(
                path.extension().and_then(|s| s.to_str()),
                Some("json" | "jsonl")
            ) && !matches!(
                name,
                "settings.json" | "config.json" | "storage.json" | "package.json"
            ) || cursor && name == "state.vscdb"
                || name.ends_with(".md") && (name.contains("history") || name.contains("session"));
            if accepted {
                if let Ok(meta) = entry.metadata() {
                    let mut mtime = meta.modified().ok();
                    let mut len = meta.len();
                    if cursor && name == "state.vscdb" {
                        // Cursor normally writes WAL pages without touching the main DB mtime.
                        let mut wal = path.as_os_str().to_os_string();
                        wal.push("-wal");
                        if let Ok(meta) = std::fs::metadata(PathBuf::from(wal)) {
                            mtime = mtime.max(meta.modified().ok());
                            len = len.saturating_add(meta.len());
                        }
                    }
                    out.push((path, mtime, len));
                }
            }
        }
    }
}

fn read_session(path: &Path, len: u64) -> Option<Value> {
    let mut file = File::open(path).ok()?;
    let offset = len.saturating_sub(MAX_READ);
    if path.extension().is_some_and(|ext| ext == "json") && offset != 0 {
        return None;
    }
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_READ).read_to_end(&mut bytes).ok()?;
    // The bounded tail can begin halfway through both a record and a UTF-8 code point.
    let complete = if offset > 0 {
        &bytes[bytes.iter().position(|byte| *byte == b'\n')? + 1..]
    } else {
        &bytes[..]
    };
    let text = std::str::from_utf8(complete).ok()?;
    if path.extension().is_some_and(|ext| ext == "md") {
        return Some(
            json!({"summary": text.lines().rev().find(|s| !s.trim().is_empty()).unwrap_or("")}),
        );
    }
    if let Ok(body) = serde_json::from_str::<Value>(&text) {
        return Some(body);
    }
    // JSONL tails can begin in the middle of a record. Only complete JSON records are used.
    text.lines()
        .rev()
        .find_map(|line| serde_json::from_str::<Value>(line).ok())
}

pub(super) fn ingest_hook(state: &AppState, provider: &str, body: Value) {
    ingest(state, provider, body, "default", None);
}

fn ingest(state: &AppState, provider: &str, body: Value, fallback_id: &str, modified: Option<i64>) {
    let body = body
        .get("session")
        .filter(|v| v.is_object())
        .unwrap_or(&body);
    if !body.is_object() {
        return;
    }
    let session = string_at(
        body,
        &[
            "/session_id",
            "/sessionId",
            "/sessionID",
            "/thread_id",
            "/thread-id",
            "/composerId",
            "/id",
        ],
    )
    .unwrap_or(fallback_id);
    let task_id = format!("{provider}:{}", clip(session, 192));
    let event = string_at(body, &["/hook_event_name", "/event", "/type"]).unwrap_or("");
    if matches!(event, "SessionEnd" | "session.deleted") {
        state.remove_task(&task_id);
        return;
    }
    let existing = state.tasks.get(&task_id).map(|task| task.value().clone());
    if existing
        .as_ref()
        .is_some_and(|t| t.node_id != state.node.node_id)
    {
        return;
    }
    let cwd = string_at(
        body,
        &["/cwd", "/directory", "/project_path", "/projectPath"],
    );
    let summary = string_at(
        body,
        &[
            "/summary",
            "/message",
            "/last_assistant_message",
            "/last-assistant-message",
            "/title",
            "/name",
        ],
    )
    .or_else(|| {
        body.get("messages")?
            .as_array()?
            .iter()
            .rev()
            .find_map(|m| string_at(m, &["/content", "/text", "/message"]))
    })
    .map(|s| clip(s, 240))
    .unwrap_or_else(|| "Local agent session".into());
    let explicit_status = string_at(
        body,
        &["/status", "/state", "/session_status", "/sessionStatus"],
    );
    let status = explicit_status
        .map(TaskStatus::parse)
        .filter(|s| *s != TaskStatus::Unknown)
        .unwrap_or_else(|| match event {
            "SessionStart" | "UserPromptSubmit" | "PreToolUse" | "turn.started"
            | "session.busy" | "running" => TaskStatus::Running,
            "PermissionRequest" | "approval-requested" | "waiting_input" | "input_required"
            | "Stop" | "turn.completed" => TaskStatus::WaitingInput,
            "PostToolUseFailure" | "error" | "turn.failed" | "session.error" => TaskStatus::Failed,
            _ => existing
                .as_ref()
                .map(|t| t.status)
                .unwrap_or(TaskStatus::Idle),
        });
    let mut telemetry = existing
        .as_ref()
        .and_then(|t| t.telemetry.clone())
        .unwrap_or_else(AgentTelemetry::default);
    update_telemetry(&mut telemetry, body);
    let now = now_ms();
    // Compute push precedence before consuming the one owned task snapshot.
    let recent_hook = modified.is_some_and(|ts| {
        existing.as_ref().is_some_and(|t| {
            t.payload
                .pointer("/_meta/hook_ts_ms")
                .and_then(Value::as_i64)
                .is_some_and(|hook| hook >= ts)
        })
    });
    let mut task = existing.unwrap_or_else(|| TaskItem {
        id: task_id.clone(),
        node_id: state.node.node_id.clone(),
        source_id: provider.into(),
        parent_id: None,
        kind: "agent.session".into(),
        title: String::new(),
        status,
        severity: status.default_severity(),
        progress: None,
        tags: vec!["agent".into(), provider.into()],
        badge: status.as_str().into(),
        summary: String::new(),
        metrics: vec![],
        payload: json!({}),
        raw: None,
        actions: vec![TaskAction {
            id: "focus".into(),
            label: "Focus terminal".into(),
            kind: "focus".into(),
            danger: false,
        }],
        started_at: Some(now),
        updated_at: now,
        ttl_ms: Some(4 * 60 * 60 * 1000),
        space_id: None,
        artifacts: vec![],
        decision: None,
        telemetry: None,
        context_capsule_id: None,
    });
    task.telemetry = Some(telemetry);
    // Passive files must not replace a more recent push status or human decision.
    if !recent_hook {
        task.status = status;
        task.severity = status.default_severity();
        task.badge = status.as_str().into();
        task.summary = summary;
        let project = cwd
            .and_then(|s| Path::new(s).file_name()?.to_str())
            .unwrap_or(provider);
        task.title = format!("{} · {}", display_name(provider), clip(project, 96));
    }
    if modified.is_none() {
        task.payload = json!({"provider": provider, "session_id": session, "cwd": cwd, "_meta": {"hook_ts_ms": now}});
        state.guardrails.record_hook_failure(&mut task, body);
    }
    task.updated_at = now;
    state.upsert_collected_task(task);
}

fn string_at<'a>(body: &'a Value, paths: &[&str]) -> Option<&'a str> {
    paths.iter().find_map(|p| {
        body.pointer(p)
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
    })
}
fn clip(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}
pub(super) fn display_name(provider: &str) -> &'static str {
    match provider {
        "opencode" => "OpenCode",
        "gemini" => "Gemini CLI",
        "cursor" => "Cursor",
        "aider" => "Aider",
        _ => "Agent",
    }
}

pub(crate) fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(dirs::home_dir)
}

pub(super) fn roots(env: &str, relative: &[&str]) -> Vec<PathBuf> {
    if let Some(root) = std::env::var_os(env)
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
    {
        return vec![root];
    }
    home_dir()
        .map(|home| relative.iter().map(|path| home.join(path)).collect())
        .unwrap_or_default()
}
