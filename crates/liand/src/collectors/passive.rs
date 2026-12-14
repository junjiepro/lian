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
    sqlite_cursor: Option<(PathBuf, Option<SystemTime>, u64)>,
    sqlite_sessions: Vec<(Value, i64)>,
}

impl PassiveCollector {
    pub(super) fn new(provider: &'static str, roots: Vec<PathBuf>) -> Self {
        Self {
            provider,
            roots,
            cursors: HashMap::new(),
            sqlite_cursor: None,
            sqlite_sessions: Vec::new(),
        }
    }

    pub(super) fn poll(&mut self, state: &AppState) {
        // Unknown providers have no SourceConfig yet; an explicit disabled source is respected.
        if state.sources.get(self.provider).is_some_and(|s| !s.enabled) {
            return;
        }
        if self.provider == "opencode" && self.poll_opencode(state) {
            return;
        }
        let mut files = Vec::new();
        if self.provider == "aider" {
            files.extend(super::aider::workspace_histories(state));
        }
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
            // Common history basenames recur in different repositories.
            let fingerprint = crate::secrets::sha256_hex(path.as_os_str().as_encoded_bytes());
            let fallback_id = format!("file:{}", &fingerprint[..24]);
            let result = if path.extension().is_some_and(|ext| ext == "vscdb") {
                self.read_cursor_db(state, &path, modified)
            } else {
                read_session(&path, len).map(|mut body| {
                    if self.provider == "aider" {
                        if let Some(cwd) = path.parent().and_then(Path::to_str) {
                            body["cwd"] = json!(cwd);
                        }
                    }
                    ingest(state, self.provider, body, &fallback_id, Some(modified))
                })
            };
            // Busy/open/read failures are retryable even without another file mutation.
            if result.is_some() {
                self.cursors.insert(path, (mtime, len));
            }
        }
        self.cursors.retain(|path, _| active.contains(path));
    }

    fn poll_opencode(&mut self, state: &AppState) -> bool {
        for root in &self.roots {
            let path = if root.extension().is_some_and(|s| s == "db") {
                root.clone()
            } else {
                root.join("opencode.db")
            };
            let Some((mtime, len)) = sqlite_signature(&path) else {
                continue;
            };
            let signature = (path.clone(), mtime, len);
            if self.sqlite_cursor.as_ref() != Some(&signature) {
                let Ok(sessions) = super::opencode::read_sessions(&path) else {
                    continue;
                };
                self.sqlite_sessions = sessions;
                self.sqlite_cursor = Some(signature);
            }
            // Cached metadata is bounded to 12 rows; age without reopening an idle SQLite DB.
            for (body, modified) in &self.sqlite_sessions {
                let mut body = body.clone();
                body["status"] = json!(passive_status(*modified).as_str());
                ingest(state, self.provider, body, "default", Some(*modified));
            }
            return true;
        }
        self.sqlite_cursor = None;
        self.sqlite_sessions.clear();
        false
    }

    fn read_cursor_db(&self, state: &AppState, path: &Path, modified: i64) -> Option<()> {
        let sessions = super::cursor::read_sessions(path).ok()?;
        for (mut body, activity) in sessions {
            let activity = activity.unwrap_or(modified);
            body["status"] = json!(passive_status(activity).as_str());
            ingest(state, self.provider, body, "default", Some(activity));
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

pub(super) fn read_session(path: &Path, len: u64) -> Option<Value> {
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
    if let Ok(body) = serde_json::from_str::<Value>(text) {
        if path.extension().is_some_and(|ext| ext == "json") {
            return Some(body);
        }
    }
    // Merge a bounded reverse window of meaningful records. Gemini appends `$set`
    // bookkeeping after messages, and often puts canonical identity only in the head.
    let mut body = jsonl_window(text).unwrap_or_else(|| json!({}));
    if offset > 0 {
        let mut head = Vec::new();
        File::open(path)
            .ok()?
            .take(MAX_READ)
            .read_to_end(&mut head)
            .ok()?;
        if let Some(metadata) = jsonl_window(&String::from_utf8_lossy(&head)) {
            for key in [
                "session_id",
                "sessionId",
                "sessionID",
                "cwd",
                "directory",
                "projectPath",
            ] {
                if body.get(key).is_none() {
                    if let Some(value) = metadata.get(key) {
                        body[key] = value.clone();
                    }
                }
            }
        }
    }
    body.as_object()
        .is_some_and(|map| !map.is_empty())
        .then_some(body)
}

pub(super) fn jsonl_window(text: &str) -> Option<Value> {
    let mut merged = serde_json::Map::new();
    for line in text.lines().rev() {
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if !record.is_object() || record.get("$set").is_some() {
            continue;
        }
        for key in [
            "session_id",
            "sessionId",
            "sessionID",
            "cwd",
            "directory",
            "projectPath",
            "type",
            "status",
        ] {
            if let Some(value) = record.get(key).filter(|v| !v.is_null()) {
                merged.entry(key).or_insert_with(|| value.clone());
            }
        }
        if !merged.contains_key("summary") {
            if let Some(summary) = session_summary(&record) {
                merged.insert("summary".into(), json!(clip(summary, 240)));
            }
        }
    }
    (!merged.is_empty()).then_some(Value::Object(merged))
}

pub(super) fn session_summary(body: &Value) -> Option<&str> {
    string_at(
        body,
        &[
            "/summary",
            "/message",
            "/message/content",
            "/message/text",
            "/content",
            "/text",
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
            .find_map(|message| {
                string_at(message, &["/content", "/text", "/message"]).or_else(|| {
                    message
                        .get("content")?
                        .as_array()?
                        .iter()
                        .find_map(|part| string_at(part, &["/text"]))
                })
            })
    })
}

pub(super) fn passive_status(activity: i64) -> TaskStatus {
    match now_ms().saturating_sub(activity) {
        age if age < 25_000 => TaskStatus::Running,
        age if age < 5 * 60 * 1000 => TaskStatus::WaitingInput,
        _ => TaskStatus::Idle,
    }
}

pub(super) fn sqlite_signature(path: &Path) -> Option<(Option<SystemTime>, u64)> {
    let meta = path.metadata().ok()?;
    let mut mtime = meta.modified().ok();
    let mut len = meta.len();
    if let Ok(wal) = sqlite_sidecar(path, "-wal").metadata() {
        mtime = mtime.max(wal.modified().ok());
        len = len.saturating_add(wal.len());
    }
    Some((mtime, len))
}

fn sqlite_sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    name.into()
}

pub(super) fn open_readonly_sqlite(path: &Path) -> rusqlite::Result<rusqlite::Connection> {
    use rusqlite::{Connection, OpenFlags};
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = if sqlite_sidecar(path, "-wal")
        .metadata()
        .is_ok_and(|meta| meta.len() > 0)
    {
        // A live WAL is authoritative. Don't use immutable=1 (which would ignore it),
        // and never create a missing SHM sidecar owned by another application.
        if !sqlite_sidecar(path, "-shm").exists() {
            return Err(rusqlite::Error::InvalidPath(path.to_path_buf()));
        }
        Connection::open_with_flags(path, flags)?
    } else {
        let path = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map_err(|_| rusqlite::Error::InvalidPath(path.to_path_buf()))?
                .join(path)
        };
        let mut uri = String::from("file:");
        for byte in path.to_string_lossy().replace('\\', "/").bytes() {
            if byte.is_ascii_alphanumeric() || b"/:._-".contains(&byte) {
                uri.push(byte as char);
            } else {
                use std::fmt::Write;
                let _ = write!(uri, "%{byte:02X}");
            }
        }
        uri.push_str("?mode=ro&immutable=1");
        Connection::open_with_flags(uri, flags | OpenFlags::SQLITE_OPEN_URI)?
    };
    conn.busy_timeout(std::time::Duration::from_millis(25))?;
    Ok(conn)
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
    let summary = session_summary(body)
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
    if !task.payload.is_object() {
        task.payload = json!({});
    }
    task.payload["provider"] = json!(provider);
    task.payload["session_id"] = json!(session);
    if let Some(cwd) = cwd {
        task.payload["cwd"] = json!(clip(cwd, 4096));
    }
    if let Some(parent) = body.get("parent_id").and_then(Value::as_str) {
        task.parent_id = Some(format!("{provider}:{}", clip(parent, 192)));
    }
    if modified.is_none() {
        if !task.payload.get("_meta").is_some_and(Value::is_object) {
            task.payload["_meta"] = json!({});
        }
        task.payload["_meta"]["hook_ts_ms"] = json!(now);
        state.guardrails.record_hook_failure(&mut task, body);
        task.updated_at = now;
    } else if !recent_hook {
        task.updated_at = modified.unwrap();
        task.ttl_ms = Some(4 * 60 * 60 * 1000);
        if now.saturating_sub(task.updated_at) >= 4 * 60 * 60 * 1000 {
            state.remove_task(&task.id);
            return;
        }
    }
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
