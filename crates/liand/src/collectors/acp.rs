//! Capability-gated ACP JSON-RPC, with push hooks and bounded managed stdio.

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use base64::Engine;
use dashmap::DashMap;
use lian_core::{
    now_ms, ActionResult, AgentTelemetry, DecisionOption, DecisionPrompt, TaskAction, TaskItem,
    TaskStatus,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;

use crate::approvals::{
    await_verdict, ApprovalKind, ApprovalRegistry, ApprovalVerdict, MAX_PENDING_APPROVALS,
};
use crate::state::{AppState, CancelToken};

const MAX_SESSIONS: usize = 8;
const MAX_LINE: usize = 256 * 1024;
const RPC_TIMEOUT: Duration = Duration::from_secs(5);
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(110);
const MAX_IN_FLIGHT: usize = 32;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AcpCapabilities {
    pub protocol_version: Option<String>,
    pub load_session: bool,
    pub list: bool,
    pub fork: bool,
    pub resume: bool,
    pub rewind: bool,
    pub quota: bool,
}

impl AcpCapabilities {
    /// Accept an initialize result or its JSON-RPC envelope. Presence of an ACP
    /// capability object (including {}) advertises support; missing flags do not.
    pub fn from_initialize(value: &Value) -> Self {
        let result = value.get("result").unwrap_or(value);
        let caps = result.get("agentCapabilities").unwrap_or(&Value::Null);
        let flag = |names: &[&str]| {
            [caps, &caps["sessionCapabilities"], &caps["session"]]
                .into_iter()
                .find_map(|scope| names.iter().find_map(|name| scope.get(*name)))
                .is_some_and(|v| match v {
                    Value::Bool(b) => *b,
                    Value::Object(_) => v
                        .get("supported")
                        .or_else(|| v.get("enabled"))
                        .map_or(true, |b| b.as_bool() == Some(true)),
                    _ => false,
                })
        };
        Self {
            protocol_version: result
                .get("protocolVersion")
                .or_else(|| result.get("protocol_version"))
                .and_then(|v| match v {
                    Value::String(s) => Some(s.clone()),
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                }),
            load_session: flag(&["loadSession", "load_session"]),
            list: flag(&["list"]),
            fork: flag(&["fork"]),
            resume: flag(&["resume"]),
            rewind: flag(&["rewind"]),
            quota: flag(&["quota"]),
        }
    }
}

pub fn capabilities_actions(caps: &AcpCapabilities) -> Vec<TaskAction> {
    let mut actions = vec![
        action("focus", "Focus", false),
        action("dismiss", "Dismiss", false),
    ];
    for (enabled, id, label, danger) in [
        (caps.rewind, "acp_rewind", "Rewind", true),
        (caps.fork, "acp_fork", "Fork session", false),
        (caps.resume, "acp_resume", "Resume", false),
    ] {
        if enabled {
            actions.push(action(id, label, danger));
        }
    }
    actions
}

fn action(id: &str, label: &str, danger: bool) -> TaskAction {
    TaskAction {
        id: id.into(),
        label: label.into(),
        kind: id.into(),
        danger,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcpConnectRequest {
    pub id: Option<String>,
    pub name: Option<String>,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    pub cwd: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcpSessionSummary {
    pub id: String,
    pub name: String,
    pub task_id: String,
    pub command: String,
    pub connected: bool,
    pub capabilities: AcpCapabilities,
}

struct Outbound {
    message: Value,
    reply: oneshot::Sender<Value>,
}

struct ManagedSession {
    summary: Mutex<AcpSessionSummary>,
    tx: mpsc::Sender<Outbound>,
    cancel: CancelToken,
}

#[derive(Default)]
struct ManagerInner {
    sessions: DashMap<String, Arc<ManagedSession>>,
    push_caps: DashMap<String, AcpCapabilities>,
    admission: Mutex<()>,
    closed: AtomicBool,
    sequence: AtomicU64,
}

impl Drop for ManagerInner {
    fn drop(&mut self) {
        for session in &self.sessions {
            session.cancel.cancel();
        }
    }
}

#[derive(Clone, Default)]
pub struct AcpManager {
    inner: Arc<ManagerInner>,
}

/// Owns the reservation across connect cancellation, EOF and bridge task exit.
struct SessionGuard {
    manager: Weak<ManagerInner>,
    session: Arc<ManagedSession>,
    state: Arc<AppState>,
    id: String,
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        self.session.cancel.cancel();
        self.session
            .summary
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .connected = false;
        let ids: Vec<_> = self
            .state
            .tasks
            .iter()
            .filter(|t| {
                t.source_id == "acp" && t.payload["acp_connection_id"].as_str() == Some(&self.id)
            })
            .map(|t| t.id.clone())
            .collect();
        for id in ids {
            self.state.mutate_task(&id, |task| {
                let mut task = task?;
                task.payload["acp_connected"] = json!(false);
                if task.decision.is_some() {
                    task.decision = None;
                    task.payload["_meta"]["decision_resolution"] = json!("fallback_terminal");
                }
                task.payload["_meta"]["bidirectional_approval"] = json!(false);
                if matches!(task.status, TaskStatus::Running | TaskStatus::WaitingInput) {
                    set_status(&mut task, TaskStatus::Idle);
                    task.summary = "ACP stdio session disconnected".into();
                }
                task.updated_at = now_ms();
                Some(task)
            });
        }
        // Release the ID only after cleanup, so reconnecting the same ID cannot
        // have its new task marked disconnected by an older guard.
        if let Some(manager) = self.manager.upgrade() {
            manager
                .sessions
                .remove_if(&self.id, |_, s| Arc::ptr_eq(s, &self.session));
        }
    }
}

impl AcpManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn handle_hook_event(
        &self,
        state: &Arc<AppState>,
        payload: Value,
    ) -> Result<Option<TaskItem>> {
        ensure!(
            !self.inner.closed.load(Ordering::Acquire),
            "ACP manager is shutting down"
        );
        ensure!(
            payload.to_string().len() <= MAX_LINE,
            "ACP message exceeds 256 KiB"
        );
        // Optional wrapper keeps transport identity separate from the JSON-RPC id.
        let msg = payload
            .get("message")
            .filter(|m| m.is_object())
            .unwrap_or(&payload);
        validate_message(msg)?;
        let connection = string_at(
            &payload,
            &["/connection_id", "/connectionId", "/agent_id", "/agentId"],
        )
        .or_else(|| string_at(msg, &["/params/connectionId", "/connection_id"]));
        let session_id =
            session_id(msg).or_else(|| string_at(&payload, &["/session_id", "/sessionId"]));
        let key = connection.or(session_id).unwrap_or("");
        if msg.get("result").is_some_and(|r| {
            r.get("agentCapabilities").is_some() || r.get("protocolVersion").is_some()
        }) {
            let caps = AcpCapabilities::from_initialize(msg);
            let _gate = self
                .inner
                .admission
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            ensure!(
                self.inner.push_caps.contains_key(key) || self.inner.push_caps.len() < 64,
                "ACP push capability cache is full"
            );
            self.inner.push_caps.insert(key.into(), caps.clone());
            let Some(id) = session_id else {
                return Ok(None);
            };
            return Ok(Some(ingest(state, msg, id, &caps, connection, None)));
        }
        if !matches!(
            msg["method"].as_str(),
            Some("session/update" | "session/quota" | "session/request_permission")
        ) {
            return Ok(None);
        }
        let id = session_id.context("ACP event is missing sessionId")?;
        let caps = self
            .inner
            .push_caps
            .get(key)
            .or_else(|| {
                if connection.is_none() {
                    self.inner.push_caps.get("")
                } else {
                    None
                }
            })
            .map(|c| c.clone())
            .unwrap_or_default();
        Ok(Some(ingest(state, msg, id, &caps, connection, None)))
    }

    pub async fn connect(
        &self,
        state: &Arc<AppState>,
        approvals: &Arc<ApprovalRegistry>,
        req: AcpConnectRequest,
    ) -> Result<AcpSessionSummary> {
        ensure!(
            !req.command.trim().is_empty(),
            "ACP command must not be empty"
        );
        ensure!(
            req.command
                .len()
                .saturating_add(req.args.iter().map(String::len).sum::<usize>())
                <= MAX_LINE,
            "ACP argv exceeds 256 KiB"
        );
        let id = req
            .id
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string());
        ensure!(
            !id.trim().is_empty() && id.len() <= 256,
            "Invalid ACP connection ID"
        );
        let (tx, rx) = mpsc::channel(MAX_IN_FLIGHT);
        let session = Arc::new(ManagedSession {
            summary: Mutex::new(AcpSessionSummary {
                id: id.clone(),
                name: req
                    .name
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| req.command.clone()),
                task_id: format!("acp:{id}"),
                command: req.command.clone(),
                connected: false,
                capabilities: AcpCapabilities::default(),
            }),
            tx,
            cancel: CancelToken::new(),
        });
        {
            let _gate = self
                .inner
                .admission
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            ensure!(
                !self.inner.closed.load(Ordering::Acquire),
                "ACP manager is shutting down"
            );
            ensure!(
                self.inner.sessions.len() < MAX_SESSIONS,
                "ACP managed session capacity reached (8)"
            );
            ensure!(
                !self.inner.sessions.contains_key(&id),
                "ACP connection ID is already managed"
            );
            self.inner.sessions.insert(id.clone(), session.clone());
        }
        let guard = SessionGuard {
            manager: Arc::downgrade(&self.inner),
            session: session.clone(),
            state: state.clone(),
            id,
        };
        let cwd = std::env::current_dir()
            .context("Resolve ACP cwd")?
            .join(req.cwd.as_deref().unwrap_or("."));
        let cwd = cwd.to_str().context("ACP cwd is not UTF-8")?;
        let mut command = Command::new(&req.command);
        command
            .args(&req.args)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = command.spawn().context("Spawn ACP agent")?;
        let mut stdin = child.stdin.take().context("ACP stdin unavailable")?;
        let mut reader = BufReader::new(child.stdout.take().context("ACP stdout unavailable")?);
        let mut buffer = Vec::new();
        let mut cancel = session.cancel.clone();
        let shutdown = state.shutdown.notified();
        tokio::pin!(shutdown);
        shutdown.as_mut().enable();
        let (caps, native_id) = tokio::select! {
            biased;
            _ = cancel.cancelled() => bail!("ACP connection cancelled"),
            _ = &mut shutdown => bail!("Daemon is shutting down"),
            result = tokio::time::timeout(RPC_TIMEOUT, async {
                let initialized = setup_request(&mut stdin, &mut reader, &mut buffer,
                    self.next_id(), "initialize", json!({"protocolVersion": 1, "clientCapabilities": {},
                        "clientInfo": {"name": "lian", "version": env!("CARGO_PKG_VERSION")}})).await?;
                let caps = AcpCapabilities::from_initialize(&initialized);
                let created = setup_request(&mut stdin, &mut reader, &mut buffer,
                    self.next_id(), "session/new", json!({"cwd": cwd, "mcpServers": []})).await?;
                let id = created["sessionId"].as_str()
                    .filter(|id| !id.is_empty() && id.len() <= 256)
                    .context("Invalid ACP session/new sessionId")?;
                Ok::<_, anyhow::Error>((caps, id.to_owned()))
            }) => result.context("ACP session setup timed out after 5s")??,
        };
        let summary = {
            let mut summary = session.summary.lock().unwrap_or_else(|e| e.into_inner());
            summary.connected = true;
            summary.capabilities = caps;
            summary.task_id = task_id(&native_id, Some(&summary.id));
            summary.clone()
        };
        let seed = json!({"jsonrpc":"2.0", "params": {"sessionId": native_id, "cwd": cwd}});
        let task = ingest(
            state,
            &seed,
            &native_id,
            &summary.capabilities,
            Some(&summary.id),
            None,
        );
        state.mutate_task(&task.id, |task| {
            let mut task = task?;
            task.title = summary.name.clone();
            task.payload["command"] = json!(req.command);
            Some(task)
        });
        let approvals = approvals.clone();
        tokio::spawn(async move {
            run_bridge(guard, approvals, child, stdin, reader, buffer, rx).await;
        });
        Ok(summary)
    }

    pub async fn invoke_capability_action(&self, task: &TaskItem, action_id: &str) -> ActionResult {
        let result = |ok, message: String| ActionResult {
            ok,
            task_id: task.id.clone(),
            action_id: action_id.into(),
            message,
        };
        if task.source_id != "acp" {
            return result(false, "Task is not an ACP session".into());
        }
        let Some(cap_name) = action_id
            .strip_prefix("acp_")
            .filter(|name| matches!(*name, "rewind" | "fork" | "resume"))
        else {
            return result(false, "Unknown ACP action".into());
        };
        let connection = task.payload["acp_connection_id"].as_str();
        let managed = connection
            .and_then(|id| self.inner.sessions.get(id).map(|s| s.clone()))
            .or_else(|| {
                self.inner
                    .sessions
                    .iter()
                    .find(|s| {
                        s.summary.lock().unwrap_or_else(|e| e.into_inner()).task_id == task.id
                    })
                    .map(|s| s.value().clone())
            });
        let summary = managed
            .as_ref()
            .map(|s| s.summary.lock().unwrap_or_else(|e| e.into_inner()).clone());
        let caps = summary
            .as_ref()
            .map(|s| s.capabilities.clone())
            .unwrap_or_else(|| {
                serde_json::from_value(task.payload["acp_capabilities"].clone()).unwrap_or_default()
            });
        let advertised = match cap_name {
            "rewind" => caps.rewind,
            "fork" => caps.fork,
            "resume" => caps.resume,
            _ => false,
        };
        if !advertised {
            return result(
                false,
                format!("Agent does not advertise ACP capability `{cap_name}`"),
            );
        }
        let Some(session) = managed
            .filter(|s| !s.cancel.is_cancelled() && summary.as_ref().is_some_and(|s| s.connected))
        else {
            return result(
                false,
                "No live ACP stdio session is attached to this task".into(),
            );
        };
        let Some(native_id) = task.payload["session_id"]
            .as_str()
            .filter(|id| !id.is_empty())
        else {
            return result(
                false,
                "No ACP protocol session ID is known; initialize does not create a session".into(),
            );
        };
        let (reply, response) = oneshot::channel();
        let outbound = Outbound {
            message: json!({"jsonrpc":"2.0", "id": self.next_id(),
            "method": format!("session/{cap_name}"), "params":{"sessionId":native_id}}),
            reply,
        };
        let mut cancel = session.cancel.clone();
        let response = tokio::select! {
            biased;
            _ = cancel.cancelled() => return result(false, "ACP stdio session disconnected".into()),
            response = tokio::time::timeout(RPC_TIMEOUT, async {
                session.tx.send(outbound).await.context("ACP stdio session disconnected")?;
                response.await.context("ACP agent disconnected before replying")
            }) => match response {
                Ok(Ok(response)) => response,
                Ok(Err(error)) => return result(false, error.to_string()),
                Err(_) => return result(false, "ACP action timed out; completion is unknown".into()),
            }
        };
        if response.get("error").is_some() {
            return result(
                false,
                format!(
                    "ACP agent rejected session/{cap_name}: {}",
                    clip(&response["error"].to_string(), 240)
                ),
            );
        }
        result(true, format!("ACP agent acknowledged session/{cap_name}"))
    }

    pub fn list_sessions(&self) -> Vec<AcpSessionSummary> {
        let mut sessions: Vec<_> = self
            .inner
            .sessions
            .iter()
            .map(|s| {
                let mut summary = s.summary.lock().unwrap_or_else(|e| e.into_inner()).clone();
                summary.connected &= !s.cancel.is_cancelled();
                summary
            })
            .collect();
        sessions.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        sessions
    }

    /// Stage 2 must call this on every daemon shutdown path: Notify alone is not sticky.
    pub fn shutdown_all(&self) {
        let _gate = self
            .inner
            .admission
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        self.inner.closed.store(true, Ordering::Release);
        for session in &self.inner.sessions {
            session.cancel.cancel();
        }
        self.inner.push_caps.clear();
    }

    fn next_id(&self) -> u64 {
        self.inner.sequence.fetch_add(1, Ordering::Relaxed) + 1
    }
}

async fn run_bridge(
    guard: SessionGuard,
    approvals: Arc<ApprovalRegistry>,
    mut child: Child,
    mut stdin: ChildStdin,
    mut reader: BufReader<ChildStdout>,
    mut buffer: Vec<u8>,
    mut outbound: mpsc::Receiver<Outbound>,
) {
    let state = &guard.state;
    let session = &guard.session;
    let mut cancel = session.cancel.clone();
    let shutdown = state.shutdown.notified();
    tokio::pin!(shutdown);
    shutdown.as_mut().enable();
    let mut pending: HashMap<u64, oneshot::Sender<Value>> = HashMap::new();
    let mut permissions = JoinSet::new();
    let result: Result<()> = async {
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = &mut shutdown => break,
                _ = child.wait() => break,
                response = permissions.join_next(), if !permissions.is_empty() => {
                    match response {
                        Some(Ok(response)) => write_message(&mut stdin, &response).await?,
                        Some(Err(error)) => bail!("ACP permission waiter failed: {error}"),
                        None => {}
                    }
                }
                request = outbound.recv() => {
                    let Some(request) = request else { break; };
                    pending.retain(|_, reply| !reply.is_closed());
                    if pending.len() >= MAX_IN_FLIGHT {
                        let _ = request.reply.send(rpc_error(&request.message["id"], -32000, "ACP request capacity reached"));
                        continue;
                    }
                    pending.insert(request.message["id"].as_u64().unwrap(), request.reply);
                    write_message(&mut stdin, &request.message).await?;
                }
                msg = read_message(&mut reader, &mut buffer) => {
                    let Some(msg) = msg? else { break; };
                    let summary = session.summary.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    match msg["method"].as_str() {
                        Some("session/update" | "session/quota") => {
                            if let Some(id) = session_id(&msg) {
                                let task = ingest(state, &msg, id, &summary.capabilities, Some(&summary.id), None);
                                session.summary.lock().unwrap_or_else(|e| e.into_inner()).task_id = task.id;
                            }
                        }
                        Some("session/request_permission") if msg.get("id").is_some() => {
                            let Some(id) = session_id(&msg) else {
                                write_message(&mut stdin, &cancelled_response(&msg["id"])).await?;
                                continue;
                            };
                            let task_id = task_id(id, Some(&summary.id));
                            // One visible native blocker per task; never orphan an older waiter.
                            if permissions.len() >= MAX_PENDING_APPROVALS || state.tasks.get(&task_id).is_some_and(|t| t.decision.as_ref().is_some_and(|d| approvals.contains(&d.id))) {
                                write_message(&mut stdin, &cancelled_response(&msg["id"])).await?;
                                continue;
                            }
                            let decision_id = format!("acp-perm:{id}:{}", uuid::Uuid::new_v4().simple());
                            let Ok((rx, approval_guard)) = approvals.register_with_kind(decision_id.clone(), task_id.clone(), APPROVAL_TIMEOUT, ApprovalKind::Acp) else {
                                write_message(&mut stdin, &cancelled_response(&msg["id"])).await?;
                                continue;
                            };
                            let Some(info) = approvals.info(&decision_id) else {
                                write_message(&mut stdin, &cancelled_response(&msg["id"])).await?;
                                continue;
                            };
                            ingest(state, &msg, id, &summary.capabilities, Some(&summary.id), Some((&decision_id, info.expires_at)));
                            session.summary.lock().unwrap_or_else(|e| e.into_inner()).task_id = task_id.clone();
                            let state = state.clone();
                            let token = session.cancel.clone();
                            permissions.spawn(async move {
                                let _guard = approval_guard;
                                let verdict = await_verdict(rx, APPROVAL_TIMEOUT, token).await;
                                let selected = match &verdict {
                                    ApprovalVerdict::Allow { option_id, .. } => selected_option(&msg["params"], option_id.as_deref()),
                                    _ => None,
                                };
                                let allowed = selected.as_deref().is_some_and(|id| {
                                    msg["params"]["options"].as_array().is_some_and(|options| options.iter().any(|option| {
                                        option["optionId"].as_str() == Some(id)
                                            && matches!(option["kind"].as_str(), Some("allow_once" | "allow_always"))
                                    }))
                                });
                                let resolution = if allowed { "approved" }
                                    else if selected.is_some() || matches!(verdict, ApprovalVerdict::Deny { .. }) { "denied" }
                                    else { "fallback_terminal" };
                                state.mutate_task(&task_id, |task| {
                                    let mut task = task?;
                                    if task.decision.as_ref().is_some_and(|d| d.id == decision_id) {
                                        task.decision = None;
                                        set_status(&mut task, if allowed { TaskStatus::Running } else { TaskStatus::Idle });
                                        task.payload["_meta"]["decision_resolution"] = json!(resolution);
                                        task.payload["_meta"]["decision_resolved_at"] = json!(now_ms());
                                        task.payload["_meta"]["bidirectional_approval"] = json!(false);
                                        task.updated_at = now_ms();
                                    }
                                    Some(task)
                                });
                                match selected {
                                    Some(option) => json!({"jsonrpc":"2.0", "id":msg["id"], "result":{"outcome":{"outcome":"selected", "optionId":option}}}),
                                    None => cancelled_response(&msg["id"]),
                                }
                            });
                        }
                        Some(_) if msg.get("id").is_some() => {
                            write_message(&mut stdin, &rpc_error(&msg["id"], -32601, "Unsupported client method")).await?;
                        }
                        None => {
                            if let Some(reply) = msg["id"].as_u64().and_then(|id| pending.remove(&id)) {
                                let _ = reply.send(msg);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        Ok(())
    }.await;
    if let Err(error) = result {
        tracing::debug!("ACP bridge {} stopped: {}", guard.id, error);
    }
    session.cancel.cancel();
    permissions.abort_all();
    while permissions.join_next().await.is_some() {}
    let _ = child.kill().await;
    let _ = child.wait().await;
}

fn ingest(
    state: &Arc<AppState>,
    msg: &Value,
    id: &str,
    caps: &AcpCapabilities,
    connection: Option<&str>,
    approval: Option<(&str, i64)>,
) -> TaskItem {
    let task_id = task_id(id, connection);
    state
        .mutate_task(&task_id, |task| {
            let now = now_ms();
            let mut task = task.unwrap_or_else(|| TaskItem {
                id: task_id.clone(),
                node_id: state.node.node_id.clone(),
                source_id: "acp".into(),
                parent_id: None,
                kind: "agent.session".into(),
                title: format!("ACP · {}", clip(id, 64)),
                status: TaskStatus::Idle,
                severity: TaskStatus::Idle.default_severity(),
                progress: None,
                tags: vec!["acp".into()],
                badge: "idle".into(),
                summary: "ACP session connected".into(),
                metrics: Vec::new(),
                payload: json!({"_meta":{}}),
                raw: None,
                actions: Vec::new(),
                started_at: Some(now),
                updated_at: now,
                ttl_ms: None,
                space_id: None,
                artifacts: Vec::new(),
                decision: None,
                telemetry: Some(AgentTelemetry::default()),
                context_capsule_id: None,
            });
            task.payload["session_id"] = json!(id);
            task.payload["acp_capabilities"] = json!(caps);
            task.actions = capabilities_actions(caps);
            if let Some(connection) = connection {
                task.payload["acp_connection_id"] = json!(connection);
                task.payload["acp_connected"] = json!(true);
            }
            let params = &msg["params"];
            let update = params.get("update").unwrap_or(params);
            let telemetry = task.telemetry.get_or_insert_with(AgentTelemetry::default);
            if let Some(model) = string_at(
                update,
                &[
                    "/currentModelId",
                    "/modelId",
                    "/model_id",
                    "/model",
                    "/model/id",
                ],
            ) {
                telemetry.model = Some(clip(model, 128));
            }
            if let Some(cwd) = string_at(params, &["/cwd"]) {
                telemetry.cwd = Some(clip(cwd, 4096));
            }
            let is_tool = matches!(
                update["sessionUpdate"].as_str(),
                Some("tool_call" | "tool_call_update")
            );
            if is_tool {
                if matches!(update["status"].as_str(), Some("completed" | "failed")) {
                    telemetry.current_tool = None;
                } else if let Some(title) = string_at(update, &["/title", "/toolCallId"]) {
                    telemetry.current_tool = Some(clip(title, 128));
                }
            }
            let usage = update
                .get("usage")
                .or_else(|| params.get("quota"))
                .unwrap_or(update);
            if let Some(used) = number_at(
                usage,
                &[
                    "/used",
                    "/usedTokens",
                    "/contextUsedTokens",
                    "/context_used_tokens",
                    "/context/used",
                    "/context/usedTokens",
                ],
            ) {
                telemetry.context_used_tokens = Some(used);
            }
            if let Some(max) = number_at(
                usage,
                &[
                    "/size",
                    "/max",
                    "/maxTokens",
                    "/limit",
                    "/contextMaxTokens",
                    "/context_max_tokens",
                    "/context/max",
                    "/context/maxTokens",
                ],
            ) {
                telemetry.context_max_tokens = Some(max);
            }
            if let Some(cost) = usage
                .pointer("/cost/amount")
                .or_else(|| usage.get("cost_usd"))
                .and_then(Value::as_f64)
            {
                telemetry.cost_usd = Some(cost);
            }
            if msg["method"] == "session/quota" {
                task.payload["acp_quota"] = params.clone();
            }
            if let Some(text) = string_at(update, &["/content/text", "/text", "/title"]) {
                task.summary = clip(text, 240);
            }
            if msg["method"] == "session/request_permission" {
                let decision_id = approval
                    .map(|(id, _)| id.to_owned())
                    .unwrap_or_else(|| format!("acp-push:{id}:{}", uuid::Uuid::new_v4().simple()));
                task.decision = Some(permission_prompt(params, decision_id, now));
                task.payload["acp_permission_options"] =
                    params.get("options").cloned().unwrap_or_else(|| json!([]));
                task.payload["_meta"]["bidirectional_approval"] = json!(approval.is_some());
                if let Some((_, expires_at)) = approval {
                    task.payload["_meta"]["approval_expires_at"] = json!(expires_at);
                }
                set_status(&mut task, TaskStatus::WaitingInput);
            } else if task.decision.is_none() {
                let status = string_at(update, &["/status"])
                    .filter(|_| !is_tool)
                    .map(TaskStatus::parse)
                    .filter(|s| *s != TaskStatus::Unknown)
                    .or_else(|| match update["sessionUpdate"].as_str() {
                        Some(
                            "agent_message_chunk"
                            | "agent_thought_chunk"
                            | "user_message_chunk"
                            | "tool_call"
                            | "tool_call_update",
                        ) => Some(TaskStatus::Running),
                        _ => None,
                    });
                if let Some(status) = status {
                    set_status(&mut task, status);
                }
            }
            task.updated_at = now;
            Some(task)
        })
        .unwrap()
}

fn permission_prompt(params: &Value, id: String, now: i64) -> DecisionPrompt {
    let mut options: Vec<DecisionOption> = params["options"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|option| {
            let id = option["optionId"].as_str()?;
            Some(DecisionOption {
                id: id.into(),
                label: clip(option["name"].as_str().unwrap_or(id), 120),
                primary: option["kind"] == "allow_once",
                danger: option["kind"] == "allow_always",
            })
        })
        .collect();
    for (id, label, primary, danger) in [
        ("approve", "Approve", true, false),
        ("deny", "Deny", false, true),
        ("dismiss", "Handle in terminal", false, false),
    ] {
        if !options.iter().any(|option| option.id == id) {
            options.push(DecisionOption {
                id: id.into(),
                label: label.into(),
                primary,
                danger,
            });
        }
    }
    DecisionPrompt {
        id,
        question: format!(
            "Allow {}?",
            clip(
                string_at(params, &["/toolCall/title", "/toolCall/kind"])
                    .unwrap_or("ACP tool call"),
                120
            )
        ),
        evidence: clip(&params["toolCall"].to_string(), 1024),
        evidence_image: None,
        options,
        blocking_count: 1,
        created_at: now,
    }
}

fn selected_option(params: &Value, requested: Option<&str>) -> Option<String> {
    let options = params["options"].as_array()?;
    if let Some(id) = requested {
        return options
            .iter()
            .any(|o| {
                o["optionId"].as_str() == Some(id)
                    && matches!(
                        o["kind"].as_str(),
                        Some("allow_once" | "allow_always" | "reject_once" | "reject_always")
                    )
            })
            .then(|| id.into());
    }
    // Generic approve must never silently grant persistent permission.
    options
        .iter()
        .find(|o| o["kind"] == "allow_once")
        .and_then(|o| o["optionId"].as_str())
        .map(str::to_owned)
}

fn task_id(id: &str, connection: Option<&str>) -> String {
    match connection {
        Some(connection) => {
            let encode = |part: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(part);
            format!("acp:{}:{}", encode(connection), encode(id))
        }
        None => format!("acp:{id}"),
    }
}

fn set_status(task: &mut TaskItem, status: TaskStatus) {
    task.status = status;
    task.severity = status.default_severity();
    task.badge = status.as_str().into();
}

fn session_id(msg: &Value) -> Option<&str> {
    string_at(
        msg,
        &[
            "/params/sessionId",
            "/params/session_id",
            "/sessionId",
            "/session_id",
            "/result/sessionId",
        ],
    )
}
fn string_at<'a>(value: &'a Value, paths: &[&str]) -> Option<&'a str> {
    paths.iter().find_map(|p| {
        value
            .pointer(p)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    })
}
fn number_at(value: &Value, paths: &[&str]) -> Option<u64> {
    paths
        .iter()
        .find_map(|p| value.pointer(p).and_then(Value::as_u64))
}
fn clip(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}
fn cancelled_response(id: &Value) -> Value {
    json!({"jsonrpc":"2.0", "id":id, "result":{"outcome":{"outcome":"cancelled"}}})
}
fn rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc":"2.0", "id":id, "error":{"code":code,"message":message}})
}
fn validate_message(msg: &Value) -> Result<()> {
    ensure!(msg["jsonrpc"] == "2.0", "Expected ACP JSON-RPC 2.0 message");
    if let Some(id) = msg.get("id") {
        ensure!(
            id.is_string() || id.is_number() || id.is_null(),
            "Invalid JSON-RPC id"
        );
    }
    if let Some(method) = msg.get("method") {
        ensure!(method.is_string(), "Invalid JSON-RPC method");
    } else {
        ensure!(
            msg.get("id").is_some() && (msg.get("result").is_some() ^ msg.get("error").is_some()),
            "Invalid JSON-RPC response"
        );
    }
    Ok(())
}

async fn setup_request(
    stdin: &mut ChildStdin,
    reader: &mut BufReader<ChildStdout>,
    buffer: &mut Vec<u8>,
    id: u64,
    method: &str,
    params: Value,
) -> Result<Value> {
    write_message(
        stdin,
        &json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params}),
    )
    .await?;
    loop {
        let mut msg = read_message(reader, buffer)
            .await?
            .context("ACP EOF during session setup")?;
        if msg["id"] == json!(id) && msg.get("method").is_none() {
            ensure!(
                msg.get("error").is_none(),
                "ACP {method} failed: {}",
                msg["error"]
            );
            ensure!(msg["result"].is_object(), "Invalid ACP {method} result");
            return Ok(msg["result"].take());
        }
        if msg.get("id").is_some() && msg.get("method").is_some() {
            let response = if msg["method"] == "session/request_permission" {
                cancelled_response(&msg["id"])
            } else {
                rpc_error(&msg["id"], -32601, "Unsupported client method")
            };
            write_message(stdin, &response).await?;
        }
    }
}

/// External buffer makes progress cancellation-safe when select! services another branch.
async fn read_message<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    buffer: &mut Vec<u8>,
) -> Result<Option<Value>> {
    loop {
        let bytes = reader.fill_buf().await?;
        if bytes.is_empty() {
            if buffer.is_empty() {
                return Ok(None);
            }
            break;
        }
        let end = bytes.iter().position(|b| *b == b'\n').map(|n| n + 1);
        let n = end.unwrap_or(bytes.len());
        ensure!(buffer.len() + n <= MAX_LINE, "ACP line exceeds 256 KiB");
        buffer.extend_from_slice(&bytes[..n]);
        reader.consume(n);
        if end.is_some() {
            if buffer.iter().all(u8::is_ascii_whitespace) {
                buffer.clear();
                continue;
            }
            break;
        }
    }
    let msg = serde_json::from_slice(buffer).context("Invalid ACP JSON line")?;
    buffer.clear();
    validate_message(&msg)?;
    Ok(Some(msg))
}

async fn write_message<W: AsyncWrite + Unpin>(writer: &mut W, msg: &Value) -> Result<()> {
    let mut line = serde_json::to_vec(msg)?;
    ensure!(line.len() < MAX_LINE, "ACP output exceeds 256 KiB");
    line.push(b'\n');
    tokio::time::timeout(RPC_TIMEOUT, async {
        writer.write_all(&line).await?;
        writer.flush().await
    })
    .await
    .context("ACP stdin write timed out")??;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capabilities_are_explicit_and_nested_flags_are_supported() {
        let caps = AcpCapabilities::from_initialize(&json!({"result":{"protocolVersion":1,
            "agentCapabilities":{"load_session":true,"sessionCapabilities":{"list":{},"fork":{},"rewind":false},"session":{"resume":true},"quota":true}}}));
        assert_eq!(caps.protocol_version.as_deref(), Some("1"));
        assert!(caps.load_session && caps.list && caps.fork && caps.resume && caps.quota);
        assert!(!caps.rewind);
        let actions = capabilities_actions(&caps);
        assert!(actions.iter().any(|a| a.id == "acp_fork" && !a.danger));
        assert!(!actions.iter().any(|a| a.id == "acp_rewind"));
        assert!(!AcpCapabilities::from_initialize(&json!({})).resume);
        assert_eq!(
            serde_json::from_value::<AcpCapabilities>(json!({})).unwrap(),
            AcpCapabilities::default()
        );
    }

    #[tokio::test]
    async fn stdio_lines_are_bounded_and_permission_selection_is_validated() {
        let oversized = vec![b'x'; MAX_LINE + 1];
        assert!(
            read_message(&mut BufReader::new(&oversized[..]), &mut Vec::new())
                .await
                .is_err()
        );
        let msg = b"\n{\"jsonrpc\":\"2.0\",\"id\":\"a\",\"result\":{}}\n";
        assert_eq!(
            read_message(&mut BufReader::new(&msg[..]), &mut Vec::new())
                .await
                .unwrap()
                .unwrap()["id"],
            "a"
        );
        let params = json!({"options":[{"optionId":"no","kind":"reject_once"},{"optionId":"once","kind":"allow_once"},{"optionId":"always","kind":"allow_always"},{"optionId":"unknown","kind":"unknown"}]});
        assert_eq!(selected_option(&params, None).as_deref(), Some("once"));
        assert_eq!(selected_option(&params, Some("no")).as_deref(), Some("no"));
        assert!(selected_option(&params, Some("invented")).is_none());
        assert!(selected_option(&params, Some("unknown")).is_none());
        assert!(selected_option(
            &json!({"options":[{"optionId":"always","kind":"allow_always"}]}),
            None
        )
        .is_none());
    }

    #[cfg(unix)]
    async fn wait_task(
        state: &Arc<AppState>,
        id: &str,
        ready: impl Fn(&TaskItem) -> bool,
    ) -> TaskItem {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Some(task) = state.tasks.get(id).filter(|task| ready(task)) {
                    break task.clone();
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn real_stdio_bridge_round_trips_permission_and_gates_actions() {
        use crate::spaces::tests::{TestState, TEST_ENV};
        let _env = TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let fixture = TestState::new();
        let manager = AcpManager::new();
        let approvals = fixture.state.approvals.clone();
        let push = manager
            .handle_hook_event(
                &fixture.state,
                json!({"jsonrpc":"2.0", "id":1, "sessionId":"push",
            "result":{"protocolVersion":1,"agentCapabilities":{"session":{"resume":true}}}}),
            )
            .unwrap()
            .unwrap();
        assert!(
            !manager
                .invoke_capability_action(&push, "acp_resume")
                .await
                .ok
        );
        let push = manager
            .handle_hook_event(
                &fixture.state,
                json!({"jsonrpc":"2.0", "method":"session/quota",
            "params":{"sessionId":"push", "quota":{"used":42,"size":100,"modelId":"model"}}}),
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            push.telemetry.as_ref().unwrap().context_used_tokens,
            Some(42)
        );
        assert_eq!(
            push.telemetry.as_ref().unwrap().context_max_tokens,
            Some(100)
        );
        assert!(push.actions.iter().any(|action| action.id == "acp_resume"));
        let push = manager
            .handle_hook_event(
                &fixture.state,
                json!({"jsonrpc":"2.0", "id":"push-perm", "method":"session/request_permission",
            "params":{"sessionId":"push", "options":[]}}),
            )
            .unwrap()
            .unwrap();
        assert_eq!(push.payload["_meta"]["bidirectional_approval"], false);
        assert!(!approvals.contains(&push.decision.unwrap().id));
        let script = r#"reply() {
value="${1#*\"id\":}"; value="${value%%,*}"
printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$value" "$2"
}
read init
reply "$init" '{"protocolVersion":1,"agentCapabilities":{"session":{"fork":true}}}'
read create
case "$create" in *'"method":"session/new"'*) ;; *) exit 6 ;; esac
case "$create" in *'"cwd":"/'*'"mcpServers":[]'*) ;; *) exit 7 ;; esac
reply "$create" '{"sessionId":"native"}'
read fork
case "$fork" in *'"method":"session/fork"'*'"sessionId":"native"'*) ;; *) exit 8 ;; esac
reply "$fork" '{}'
printf '%s\n' '{"jsonrpc":"2.0","id":"permission","method":"session/request_permission","params":{"sessionId":"native","toolCall":{"title":"Read file"},"options":[{"optionId":"once","name":"Allow once","kind":"allow_once"},{"optionId":"always","name":"Always allow","kind":"allow_always"}]}}'
read approval
case "$approval" in *'"optionId":"once"'*) ;; *) exit 9 ;; esac
read fork
reply "$fork" '{}'
printf '%s\n' '{"jsonrpc":"2.0","id":"reject","method":"session/request_permission","params":{"sessionId":"native","toolCall":{"title":"Write file"},"options":[{"optionId":"no","name":"Reject","kind":"reject_once"}]}}'
read rejection
case "$rejection" in *'"outcome":"selected"'*'"optionId":"no"'*|*'"optionId":"no"'*'"outcome":"selected"'*) ;; *) exit 10 ;; esac
read stop
"#;
        let mut sessions = Vec::new();
        for id in ["bridge", "other"] {
            let summary = manager
                .connect(
                    &fixture.state,
                    &approvals,
                    AcpConnectRequest {
                        id: Some(id.into()),
                        name: None,
                        command: "sh".into(),
                        args: vec!["-c".into(), script.into()],
                        cwd: None,
                    },
                )
                .await
                .unwrap();
            assert_eq!(summary.task_id, task_id("native", Some(id)));
            let task = fixture.state.tasks.get(&summary.task_id).unwrap().clone();
            assert_eq!(task.payload["session_id"], "native");
            assert!(task.decision.is_none());
            sessions.push(task);
        }
        assert_ne!(sessions[0].id, sessions[1].id);
        let denied = manager
            .invoke_capability_action(&sessions[0], "acp_rewind")
            .await;
        assert!(!denied.ok);
        assert_eq!(
            denied.message,
            "Agent does not advertise ACP capability `rewind`"
        );
        for task in &sessions {
            let fork = manager.invoke_capability_action(task, "acp_fork").await;
            assert!(fork.ok, "{}", fork.message);
        }
        let task = wait_task(&fixture.state, &sessions[0].id, |t| t.decision.is_some()).await;
        let other = wait_task(&fixture.state, &sessions[1].id, |t| t.decision.is_some()).await;
        let decision = task.decision.as_ref().unwrap().id.clone();
        let other_decision = other.decision.as_ref().unwrap().id.clone();
        assert_eq!(approvals.info(&decision).unwrap().kind, ApprovalKind::Acp);
        assert_eq!(approvals.info(&decision).unwrap().task_id, task.id);
        approvals
            .resolve(
                &decision,
                ApprovalVerdict::Allow {
                    updated_input: None,
                    option_id: None,
                },
            )
            .unwrap();
        let task = wait_task(&fixture.state, &task.id, |t| t.decision.is_none()).await;
        assert_eq!(task.status, TaskStatus::Running);
        assert_eq!(task.payload["_meta"]["decision_resolution"], "approved");
        assert!(manager.invoke_capability_action(&task, "acp_fork").await.ok);
        let task = wait_task(&fixture.state, &task.id, |t| t.decision.is_some()).await;
        let rejection = task.decision.as_ref().unwrap().id.clone();
        approvals
            .resolve(
                &rejection,
                ApprovalVerdict::Allow {
                    updated_input: None,
                    option_id: Some("no".into()),
                },
            )
            .unwrap();
        let task = wait_task(&fixture.state, &task.id, |t| t.decision.is_none()).await;
        assert_eq!(task.status, TaskStatus::Idle);
        assert_eq!(task.payload["_meta"]["decision_resolution"], "denied");
        manager
            .inner
            .sessions
            .get("bridge")
            .unwrap()
            .cancel
            .cancel();
        let disconnected = wait_task(&fixture.state, &task.id, |t| {
            t.payload["acp_connected"] == false
        })
        .await;
        assert_eq!(disconnected.status, TaskStatus::Idle);
        let other = fixture.state.tasks.get(&other.id).unwrap().clone();
        assert_eq!(other.decision.as_ref().unwrap().id, other_decision);
        assert_eq!(other.status, TaskStatus::WaitingInput);
        assert!(approvals.contains(&other_decision));
        approvals
            .resolve(
                &other_decision,
                ApprovalVerdict::Allow {
                    updated_input: None,
                    option_id: None,
                },
            )
            .unwrap();
        assert_eq!(
            wait_task(&fixture.state, &other.id, |t| t.decision.is_none())
                .await
                .status,
            TaskStatus::Running
        );
        manager.shutdown_all();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !manager.list_sessions().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert!(!approvals.contains(&decision));
        assert!(!approvals.contains(&other_decision));
        assert_eq!(
            fixture.state.tasks.get(&other.id).unwrap().payload["acp_connected"],
            false
        );
    }
}
