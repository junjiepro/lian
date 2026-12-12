use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Component, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, Utf8Bytes, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use lian_core::{
    constant_time_eq, current_target_triple, now_ms, resolve_web_dir, ActionResult,
    ArchiveArtifactRequest, ArtifactItem, BoardConfig, CloudAuthRequest, CloudStatus,
    EmitTaskRequest, HealthResponse, LianWebConfig, NodeInfo, PairInfo, PeerConfig, PeerPermission,
    PluginInfo, PublishArtifactRequest, ResolveDecisionRequest, SourceConfig, SourceKind,
    SystemVersionInfo, TaskItem, TaskStatus, TrustedPeer, WebMode, WsClientFrame, WsServerFrame,
    WsTier,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::{broadcast, mpsc, watch};
use tower_http::cors::{AllowOrigin, Any, CorsLayer};
use tracing::debug;

use crate::actions;
use crate::collectors;
use crate::ipc;
use crate::mesh;
use crate::state::{serialize_frame_for_tier, AppState};

const LOCAL_SESSION_COOKIE_NAME: &str = "lian_local_session";

pub fn build_router(state: Arc<AppState>) -> Router {
    // Strict daemon-origin-only CORS for `/v1/*` (no sibling-port or untrusted origin credentials).
    let cors = loopback_cors(state.listen_port);

    // Public read-only discovery endpoints keep `Access-Control-Allow-Origin: *`.
    let public_config_cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([Method::GET, Method::OPTIONS])
        .allow_headers([header::ACCEPT, header::CONTENT_TYPE]);

    let protected_v1 = Router::new()
        .route("/v1/tasks", get(list_tasks))
        .route("/v1/tasks/emit", post(emit_task))
        .route("/v1/tasks/focus-waiting", post(focus_next_waiting))
        .route("/v1/tasks/{id}/raw", get(get_task_raw))
        .route("/v1/artifacts", post(publish_artifact))
        .route("/v1/artifacts/{id}/archive", post(archive_artifact))
        .route("/v1/decisions/{id}/resolve", post(resolve_decision))
        .route("/v1/tasks/{id}", delete(delete_task))
        .route(
            "/v1/tasks/{id}/actions/{action_id}",
            post(invoke_task_action),
        )
        .route("/v1/hooks/{provider}", post(ingest_hook))
        .route("/v1/boards", get(list_boards))
        .route("/v1/boards/{id}", put(save_board).delete(delete_board))
        .route("/v1/sources", get(list_sources))
        .route("/v1/sources/{id}", put(save_source).delete(delete_source))
        .route("/v1/sources/{id}/run", post(run_source))
        // M2: Plugin Manager
        .route("/v1/plugins", get(list_plugins))
        .route("/v1/plugins/install", post(install_plugin))
        .route("/v1/plugins/{id}/enable", post(enable_plugin))
        .route("/v1/plugins/{id}/disable", post(disable_plugin))
        .route("/v1/plugins/{id}", delete(remove_plugin))
        // M3: Multi-machine Mesh management
        .route("/v1/nodes", get(list_nodes))
        .route("/v1/nodes/pair-info", get(get_pair_info))
        .route("/v1/nodes/discover", get(discover_nodes))
        .route("/v1/nodes/{node_id}/boards", get(list_node_boards))
        .route("/v1/peers", get(list_peers).post(add_peer))
        .route("/v1/peers/{id}", delete(remove_peer))
        .route("/v1/trusted-peers", get(list_trusted_peers))
        .route(
            "/v1/trusted-peers/{node_id}",
            patch(update_trusted_peer_permission).delete(revoke_trusted_peer),
        )
        // M4: Supabase Cloud Sync
        .route("/v1/cloud/status", get(cloud_status))
        .route("/v1/cloud/login", post(cloud_login))
        .route("/v1/cloud/signup", post(cloud_signup))
        .route("/v1/cloud/logout", post(cloud_logout))
        .route("/v1/cloud/sync", post(cloud_sync))
        // M6: System Version / Shutdown
        .route("/v1/system/version", get(system_version))
        .route("/v1/system/shutdown", post(system_shutdown))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            require_local_auth,
        ));

    let v1_router = Router::new()
        .route("/v1/health", get(health))
        // Client WS authenticates via Bearer, `?token=`, `lian_local_session` cookie, or first-frame Auth
        .route("/v1/ws", get(ws_handler))
        // Inbound Mesh Peer WS enforces Ed25519 challenge-response authentication
        .route("/v1/peer/ws", get(peer_ws_handler))
        .merge(protected_v1)
        .layer(cors);

    let public_config_router = Router::new()
        .route("/api/lian-config.json", get(local_web_config))
        .route("/.well-known/lian-cloud.json", get(local_web_config))
        .layer(public_config_cors);

    Router::new()
        .merge(v1_router)
        .merge(public_config_router)
        // M5: Local Web static bundle hosting (SPA fallback, sets HttpOnly SameSite=Strict session cookie)
        .fallback(serve_local_web)
        .with_state(state)
}

fn loopback_cors(listen_port: u16) -> CorsLayer {
    CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(
            move |origin: &HeaderValue, _req: &axum::http::request::Parts| {
                is_daemon_origin(origin, listen_port)
            },
        ))
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE, header::ACCEPT])
        .allow_credentials(true)
}

fn is_daemon_origin(origin: &HeaderValue, listen_port: u16) -> bool {
    let Ok(raw) = origin.to_str() else {
        return false;
    };
    let Some(rest) = raw.strip_prefix("http://") else {
        return false;
    };
    if rest.contains('/') || rest.contains('?') || rest.contains('#') || rest.contains('@') {
        return false;
    }
    let port_part = if let Some(after) = rest.strip_prefix("[::1]") {
        after
    } else if let Some(after) = rest.strip_prefix("127.0.0.1") {
        after
    } else if let Some(after) = rest.strip_prefix("localhost") {
        after
    } else {
        return false;
    };
    if port_part.is_empty() {
        return listen_port == 80;
    }
    let Some(port_str) = port_part.strip_prefix(':') else {
        return false;
    };
    !port_str.is_empty()
        && !port_str.starts_with('0')
        && port_str.bytes().all(|b| b.is_ascii_digit())
        && port_str.parse::<u16>() == Ok(listen_port)
}

/// Cookie credentials must never be issued to or accepted from a DNS-rebound host.
fn is_valid_daemon_host(headers: &HeaderMap, state: &AppState) -> bool {
    let mut hosts = headers.get_all(header::HOST).iter();
    let Some(host) = hosts.next().and_then(|value| value.to_str().ok()) else {
        return false;
    };
    if hosts.next().is_some() {
        return false;
    }
    let Ok(authority) = host.parse::<axum::http::uri::Authority>() else {
        return false;
    };
    // Authority also permits userinfo and an empty/non-numeric port; Host must not.
    if host.contains('@') || host.ends_with(':') {
        return false;
    }
    match authority.port() {
        Some(port) if port.as_u16() != state.listen_port => return false,
        None if host != authority.host() || state.listen_port != 80 => return false,
        _ => {}
    }
    let request_host = authority.host();
    if matches!(request_host, "127.0.0.1" | "[::1]")
        || request_host.eq_ignore_ascii_case("localhost")
    {
        return true;
    }
    let listen_host = state.listen_host.trim_matches(['[', ']']);
    match listen_host.parse::<std::net::IpAddr>() {
        Ok(address) if !address.is_unspecified() && !address.is_loopback() => {
            request_host.trim_matches(['[', ']']) == listen_host
        }
        _ => false,
    }
}

fn is_same_origin_fetch_site(headers: &HeaderMap) -> bool {
    headers
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().eq_ignore_ascii_case("same-origin"))
        .unwrap_or(false)
}

fn is_state_mutating_method(method: &Method) -> bool {
    !matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

fn local_session_cookie_value(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"lian-local-session-v1:");
    hasher.update(token.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut hex, "{:02x}", b);
    }
    hex
}

fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    let (scheme, token) = raw.split_once(' ')?;
    if scheme.eq_ignore_ascii_case("bearer") {
        let tok = token.trim();
        if !tok.is_empty() {
            return Some(tok);
        }
    }
    None
}

fn extract_cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    for val in headers.get_all(header::COOKIE) {
        let Ok(raw) = val.to_str() else { continue };
        for part in raw.split(';') {
            let trimmed = part.trim();
            if let Some((k, v)) = trimmed.split_once('=') {
                if k.trim() == name {
                    return Some(v.trim());
                }
            }
        }
    }
    None
}

fn is_authorized_headers(method: &Method, headers: &HeaderMap, state: &AppState) -> bool {
    if let Some(bearer) = extract_bearer_token(headers) {
        if constant_time_eq(bearer, &state.token) {
            return true;
        }
    }
    if !is_valid_daemon_host(headers, state) {
        return false;
    }
    if let Some(cookie_val) = extract_cookie(headers, LOCAL_SESSION_COOKIE_NAME) {
        let expected = local_session_cookie_value(&state.token);
        if constant_time_eq(cookie_val, &expected) {
            let origin = headers.get(header::ORIGIN);
            let origin_matches = origin
                .map(|o| is_daemon_origin(o, state.listen_port))
                .unwrap_or(false);
            // (a) If Origin header is present, it MUST match this daemon's exact origin.
            if origin.is_some() && !origin_matches {
                return false;
            }
            // (b) Non-safe / state-mutating methods require matching Origin OR Sec-Fetch-Site: same-origin.
            if is_state_mutating_method(method)
                && !(origin_matches || is_same_origin_fetch_site(headers))
            {
                return false;
            }
            return true;
        }
    }
    false
}

fn unauthorized_response() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({ "error": "unauthorized" })),
    )
        .into_response()
}

async fn require_local_auth(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    if is_authorized_headers(req.method(), req.headers(), &state) {
        next.run(req).await
    } else {
        unauthorized_response()
    }
}

fn attach_local_session_cookie(resp: &mut Response, token: &str) {
    let cookie = format!(
        "{LOCAL_SESSION_COOKIE_NAME}={}; HttpOnly; SameSite=Strict; Path=/",
        local_session_cookie_value(token)
    );
    if let Ok(val) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, val);
    }
}

async fn health(State(state): State<Arc<AppState>>) -> Json<HealthResponse> {
    let task_count = state.tasks.len();
    let waiting_count = state
        .tasks
        .iter()
        .filter(|e| e.value().status == TaskStatus::WaitingInput)
        .count();

    // Non-sensitive summary only: never expose tokens, paths, or private addresses.
    let mut safe_node = state.node.clone();
    safe_node.public_key = None;
    safe_node.address = None;

    Json(HealthResponse {
        ok: true,
        node: safe_node,
        uptime_ms: now_ms().saturating_sub(state.started_at),
        task_count,
        waiting_count,
        board_count: state.boards.len(),
        source_count: state.sources.len(),
        peer_count: state.peers.len(),
        plugin_count: state.plugins.list_plugins().len(),
        cloud_connected: state.cloud.status().authenticated,
    })
}

async fn list_tasks(
    State(state): State<Arc<AppState>>,
    Query(q): Query<HashMap<String, String>>,
) -> Json<Vec<TaskItem>> {
    let mut tasks = state.snapshot_tasks();

    if let Some(status_filter) = q.get("status") {
        let wanted = TaskStatus::parse(status_filter);
        tasks.retain(|t| t.status == wanted);
    }
    if let Some(source_filter) = q.get("source") {
        tasks.retain(|t| t.source_id == *source_filter || t.source_id.starts_with(source_filter));
    }
    if let Some(node_filter) = q.get("node") {
        if node_filter == "local" {
            tasks.retain(|t| t.node_id == state.node.node_id);
        } else {
            let matching_node_id = state
                .snapshot_nodes()
                .into_iter()
                .find(|n| n.node_id == *node_filter || n.hostname == *node_filter)
                .map(|n| n.node_id);
            if let Some(nid) = matching_node_id {
                tasks.retain(|t| t.node_id == nid);
            } else {
                tasks.retain(|t| t.node_id == *node_filter);
            }
        }
    }
    if let Some(board_id) = q.get("board") {
        if let Some(board) = state.boards.get(board_id) {
            let selectors: Vec<_> = board
                .widgets
                .iter()
                .filter(|w| w.view_level != lian_core::ViewLevel::Hidden)
                .map(|w| w.selector.clone())
                .collect();
            tasks.retain(|t| selectors.iter().any(|sel| sel.matches(t)));
        }
    }

    Json(tasks)
}

async fn emit_task(
    State(state): State<Arc<AppState>>,
    Json(req): Json<EmitTaskRequest>,
) -> impl IntoResponse {
    let now = now_ms();
    let severity = req
        .severity
        .unwrap_or_else(|| req.status.default_severity());
    let badge = req.badge.unwrap_or_else(|| req.status.as_str().to_string());

    let task = TaskItem {
        id: req.id,
        node_id: state.node.node_id.clone(),
        source_id: req.source_id,
        parent_id: req.parent_id,
        kind: req.kind,
        title: req.title,
        status: req.status,
        severity,
        progress: req.progress,
        tags: req.tags,
        badge,
        summary: req.summary,
        metrics: req.metrics,
        payload: req.payload,
        raw: req.raw,
        actions: req.actions,
        started_at: Some(now),
        updated_at: now,
        ttl_ms: req.ttl_ms,
        space_id: req.space_id,
        artifacts: req.artifacts,
        decision: req.decision,
        telemetry: req.telemetry,
        context_capsule_id: req.context_capsule_id,
    };

    state.upsert_task(task.clone());
    (StatusCode::OK, Json(task))
}

async fn publish_artifact(
    State(state): State<Arc<AppState>>,
    Json(req): Json<PublishArtifactRequest>,
) -> impl IntoResponse {
    let now = now_ms();
    let mut published = None;
    state.mutate_task(&req.task_id, |current| {
        let mut task = current.unwrap_or_else(|| TaskItem {
            id: req.task_id.clone(),
            node_id: state.node.node_id.clone(),
            source_id: "artifact".into(),
            parent_id: None,
            kind: "artifact".into(),
            title: req.title.clone(),
            status: TaskStatus::Succeeded,
            severity: TaskStatus::Succeeded.default_severity(),
            progress: None,
            tags: vec![],
            badge: "succeeded".into(),
            summary: req.summary.clone(),
            metrics: vec![],
            payload: Value::Null,
            raw: None,
            actions: vec![],
            started_at: Some(now),
            updated_at: now,
            ttl_ms: None,
            space_id: req.space_id.clone(),
            artifacts: vec![],
            decision: None,
            telemetry: None,
            context_capsule_id: req.context_capsule_id.clone(),
        });
        let artifact = ArtifactItem {
            id: req.id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            task_id: task.id.clone(),
            space_id: req.space_id.or_else(|| task.space_id.clone()),
            kind: req.kind,
            title: req.title,
            summary: req.summary,
            uri: req.uri,
            preview: req.preview,
            context_capsule_id: req.context_capsule_id,
            actions: req.actions,
            archived: false,
            created_at: now,
        };
        if let Some(existing) = task.artifacts.iter_mut().find(|a| a.id == artifact.id) {
            *existing = artifact.clone();
        } else {
            task.artifacts.push(artifact.clone());
        }
        if task.space_id.is_none() {
            task.space_id = artifact.space_id.clone();
        }
        task.updated_at = now;
        published = Some(artifact);
        Some(task)
    });
    (
        StatusCode::OK,
        Json(published.expect("publication always commits")),
    )
}

async fn archive_artifact(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<ArchiveArtifactRequest>,
) -> impl IntoResponse {
    let task_id = state
        .tasks
        .iter()
        .find(|t| t.artifacts.iter().any(|a| a.id == id))
        .map(|t| t.id.clone());
    let archived = req.archived.unwrap_or(true);
    let updated = task_id.and_then(|task_id| {
        state.mutate_task(&task_id, |current| {
            let mut task = current?;
            task.artifacts.iter_mut().find(|a| a.id == id)?.archived = archived;
            task.updated_at = now_ms();
            Some(task)
        })
    });
    if updated.is_none() {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "artifact not found", "id": id })),
        );
    }
    (
        StatusCode::OK,
        Json(json!({ "ok": true, "id": id, "archived": archived })),
    )
}

async fn resolve_decision(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<ResolveDecisionRequest>,
) -> impl IntoResponse {
    let task = state
        .tasks
        .iter()
        .find(|t| t.decision.as_ref().is_some_and(|d| d.id == id))
        .map(|t| t.value().clone())
        .or_else(|| {
            state
                .tasks
                .get(&id)
                .filter(|t| t.decision.is_some())
                .map(|t| t.value().clone())
        });
    let Some(task) = task else {
        return (
            StatusCode::NOT_FOUND,
            Json(ActionResult {
                ok: false,
                task_id: id,
                action_id: format!("decision:{}", req.option_id),
                message: "Decision not found".into(),
            }),
        );
    };
    let option = task
        .decision
        .as_ref()
        .and_then(|d| d.options.iter().find(|o| o.id == req.option_id));
    let dismissing = matches!(req.option_id.as_str(), "reject" | "dismiss" | "cancel");
    if option.is_none() && !dismissing {
        return (
            StatusCode::BAD_REQUEST,
            Json(ActionResult {
                ok: false,
                task_id: task.id,
                action_id: format!("decision:{}", req.option_id),
                message: "Unknown decision option".into(),
            }),
        );
    }
    let action_id = format!("decision:{}", req.option_id);
    let focus_message = if req.option_id == "focus" {
        let (focused, message) = crate::focus::focus_task(&task).await;
        if !focused {
            // A failed jump must not hide a permission prompt or claim the agent resumed.
            let decision_id = task.decision.as_ref().map(|d| d.id.clone());
            state.mutate_task(&task.id, |current| {
                let mut current = current?;
                if current.decision.as_ref().map(|d| &d.id) != decision_id.as_ref() {
                    return None;
                }
                current.status = TaskStatus::WaitingInput;
                current.severity = TaskStatus::WaitingInput.default_severity();
                current.badge = TaskStatus::WaitingInput.as_str().into();
                Some(current)
            });
            let result = ActionResult {
                ok: false,
                task_id: task.id,
                action_id,
                message,
            };
            state.broadcast(WsServerFrame::ActionResult {
                result: result.clone(),
            });
            return (StatusCode::OK, Json(result));
        }
        Some(message)
    } else {
        None
    };
    let task_id = task.id.clone();
    let decision_id = task
        .decision
        .as_ref()
        .map(|d| d.id.clone())
        .unwrap_or_default();
    // Mutate only decision/status fields on the latest task. Never hold the commit gate
    // while focusing a desktop or awaiting an L2 plugin response.
    let resolved = state.mutate_task(&task_id, |current| {
        let mut task = current?;
        let decision = task.decision.as_ref()?;
        if decision.id != decision_id {
            return None;
        }
        let option = decision.options.iter().find(|o| o.id == req.option_id);
        if option.is_none() && !dismissing {
            return None;
        }
        task.status = if dismissing || option.is_some_and(|o| o.danger) {
            TaskStatus::Idle
        } else {
            TaskStatus::Running
        };
        task.severity = task.status.default_severity();
        task.badge = task.status.as_str().into();
        task.decision = None;
        task.updated_at = now_ms();
        Some(task)
    });
    let Some(resolved) = resolved else {
        return (
            StatusCode::NOT_FOUND,
            Json(ActionResult {
                ok: false,
                task_id,
                action_id,
                message: "Decision is no longer available".into(),
            }),
        );
    };
    let source_id = resolved.source_id;
    let forwarded = state
        .plugins
        .send_action(&source_id, &task_id, &action_id)
        .await;
    let mut message = format!("Resolved decision with `{}`", req.option_id);
    if let Some(focus_message) = focus_message {
        message.push_str(" · ");
        message.push_str(&focus_message);
    }
    if forwarded {
        message.push_str(" · forwarded to plugin");
    }
    if let Some(note) = req.note.filter(|n| !n.trim().is_empty()) {
        message.push_str(" · ");
        message.extend(note.chars().take(512));
    }
    let result = ActionResult {
        ok: true,
        task_id,
        action_id,
        message,
    };
    state.broadcast(WsServerFrame::ActionResult {
        result: result.clone(),
    });
    (StatusCode::OK, Json(result))
}

async fn get_task_raw(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match state.tasks.get(&id) {
        Some(task) => (
            StatusCode::OK,
            Json(json!({
                "id": task.id, "raw": task.raw, "payload": task.payload,
            })),
        ),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found", "id": id })),
        ),
    }
}

async fn focus_next_waiting(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let task_id = state
        .tasks
        .iter()
        .filter(|t| t.status == TaskStatus::WaitingInput || t.decision.is_some())
        .min_by(|a, b| {
            a.updated_at
                .cmp(&b.updated_at)
                .then_with(|| a.id.cmp(&b.id))
        })
        .map(|t| t.id.clone());
    let Some(task_id) = task_id else {
        return (
            StatusCode::NOT_FOUND,
            Json(ActionResult {
                ok: false,
                task_id: String::new(),
                action_id: "focus".into(),
                message: "No task is waiting for input".into(),
            }),
        );
    };
    let result = actions::invoke_action(&state, &task_id, "focus").await;
    let code = if result.ok {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    (code, Json(result))
}

async fn delete_task(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    if state.remove_task(&id) {
        (StatusCode::OK, Json(json!({ "deleted": true, "id": id })))
    } else {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "deleted": false, "id": id })),
        )
    }
}

async fn invoke_task_action(
    State(state): State<Arc<AppState>>,
    Path((id, action_id)): Path<(String, String)>,
) -> impl IntoResponse {
    let res = actions::invoke_action(&state, &id, &action_id).await;
    let code = if res.ok {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    (code, Json(res))
}

async fn ingest_hook(
    State(state): State<Arc<AppState>>,
    Path(provider): Path<String>,
    body_bytes: axum::body::Bytes,
) -> impl IntoResponse {
    let body: Value = if body_bytes.is_empty() {
        json!({})
    } else {
        match serde_json::from_slice::<Value>(&body_bytes) {
            Ok(body) => body,
            Err(_) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "ok": false, "error": "invalid JSON payload" })),
                );
            }
        }
    };
    if ipc::dispatch_hook(&state, &provider, body) {
        (StatusCode::OK, Json(json!({ "ok": true })))
    } else {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": format!("unknown provider: {provider}") })),
        )
    }
}

async fn list_boards(State(state): State<Arc<AppState>>) -> Json<Vec<BoardConfig>> {
    Json(state.snapshot_boards())
}

async fn save_board(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(mut board): Json<BoardConfig>,
) -> impl IntoResponse {
    board.id = id;
    match state.save_board(board.clone()) {
        Ok(()) => (StatusCode::OK, Json(json!(board))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        ),
    }
}

async fn delete_board(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    state.boards.remove(&id);
    if let Ok(db) = state.db.lock() {
        let _ = db.delete_board(&id);
    }
    (StatusCode::OK, Json(json!({ "deleted": true, "id": id })))
}

async fn list_sources(State(state): State<Arc<AppState>>) -> Json<Vec<SourceConfig>> {
    Json(state.snapshot_sources())
}

async fn save_source(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(mut source): Json<SourceConfig>,
) -> impl IntoResponse {
    source.id = id;
    match state.save_source(source.clone()) {
        Ok(()) => {
            collectors::cancel_source(&state, &source.id);
            if source.kind == SourceKind::Cli && source.enabled {
                collectors::spawn_cli_source(Arc::clone(&state), source.clone());
            }
            (StatusCode::OK, Json(json!(source)))
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        ),
    }
}

async fn delete_source(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    collectors::cancel_source(&state, &id);
    state.sources.remove(&id);
    if let Ok(db) = state.db.lock() {
        let _ = db.delete_source(&id);
    }
    (StatusCode::OK, Json(json!({ "deleted": true, "id": id })))
}

async fn run_source(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let source = match state.sources.get(&id) {
        Some(s) => s.clone(),
        None => {
            if state.plugins.send_refresh(&id).await {
                return (StatusCode::OK, Json(json!({ "ok": true, "id": id })));
            }
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": "source not found" })),
            );
        }
    };
    collectors::run_source_once(&state, &source).await;
    (StatusCode::OK, Json(json!({ "ok": true, "id": id })))
}

// --- M2: Plugin Manager Endpoints ---

async fn list_plugins(State(state): State<Arc<AppState>>) -> Json<Vec<PluginInfo>> {
    Json(state.plugins.list_plugins())
}

#[derive(Deserialize)]
struct InstallPluginReq {
    toml: String,
}

async fn install_plugin(
    State(state): State<Arc<AppState>>,
    Json(req): Json<InstallPluginReq>,
) -> impl IntoResponse {
    match state.plugins.install_from_toml(&state, &req.toml) {
        Ok(info) => (StatusCode::OK, Json(json!(info))),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        ),
    }
}

async fn enable_plugin(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match state.plugins.set_enabled(&state, &id, true) {
        Ok(info) => (StatusCode::OK, Json(json!(info))),
        Err(e) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": e.to_string() })),
        ),
    }
}

async fn disable_plugin(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match state.plugins.set_enabled(&state, &id, false) {
        Ok(info) => (StatusCode::OK, Json(json!(info))),
        Err(e) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": e.to_string() })),
        ),
    }
}

async fn remove_plugin(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match state.plugins.remove_plugin(&state, &id) {
        Ok(true) => (StatusCode::OK, Json(json!({ "deleted": true, "id": id }))),
        Ok(false) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "deleted": false, "id": id })),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        ),
    }
}

// --- M3: Multi-Machine Mesh Endpoints ---

async fn list_nodes(State(state): State<Arc<AppState>>) -> Json<Vec<NodeInfo>> {
    Json(state.snapshot_nodes())
}

async fn get_pair_info(State(state): State<Arc<AppState>>) -> Json<PairInfo> {
    Json(state.pair_info())
}

async fn discover_nodes() -> Json<Vec<lian_core::DiscoveredPeer>> {
    let discovered = tokio::task::spawn_blocking(|| mesh::discover_lan_peers(1800))
        .await
        .unwrap_or_default();
    Json(discovered)
}

async fn list_node_boards(
    State(state): State<Arc<AppState>>,
    Path(node_id): Path<String>,
) -> impl IntoResponse {
    if node_id == "local" || node_id == state.node.node_id || node_id == state.node.hostname {
        return (StatusCode::OK, Json(json!(state.snapshot_boards())));
    }
    if let Some(boards) = state.remote_boards.get(&node_id) {
        return (StatusCode::OK, Json(json!(boards.clone())));
    }
    // Also support lookup by hostname
    if let Some(n) = state
        .snapshot_nodes()
        .into_iter()
        .find(|n| n.node_id == node_id || n.hostname == node_id)
    {
        if let Some(boards) = state.remote_boards.get(&n.node_id) {
            return (StatusCode::OK, Json(json!(boards.clone())));
        }
        // Cloud-synced nodes share the user's Control Plane boards (`lian_boards`)
        if n.address.as_deref() == Some("supabase://cloud") {
            return (StatusCode::OK, Json(json!(state.snapshot_boards())));
        }
    }
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "error": format!("node `{node_id}` not found") })),
    )
}

async fn list_peers(State(state): State<Arc<AppState>>) -> Json<Vec<PeerConfig>> {
    Json(state.snapshot_peers())
}

async fn add_peer(
    State(state): State<Arc<AppState>>,
    Json(mut peer): Json<PeerConfig>,
) -> impl IntoResponse {
    if peer.id.trim().is_empty() {
        peer.id = format!("peer-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    }
    if let Err(e) = state.save_peer_metadata_only(peer.clone()) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        );
    }
    if peer.enabled {
        mesh::spawn_peer_connector(Arc::clone(&state), peer.clone());
    }
    (StatusCode::OK, Json(json!(peer)))
}

async fn remove_peer(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    mesh::stop_peer_connector(&state, &id);
    let existed = state.peers.remove(&id).is_some();
    if let Ok(db) = state.db.lock() {
        let _ = db.delete_peer(&id);
    }
    state.broadcast_nodes();
    (
        StatusCode::OK,
        Json(json!({ "deleted": existed, "id": id })),
    )
}

async fn list_trusted_peers(State(state): State<Arc<AppState>>) -> Json<Vec<TrustedPeer>> {
    let out: Vec<TrustedPeer> = state
        .trusted_peers
        .iter()
        .map(|e| e.value().clone())
        .collect();
    Json(out)
}

#[derive(Deserialize)]
struct UpdatePermReq {
    permission: PeerPermission,
}

async fn update_trusted_peer_permission(
    State(state): State<Arc<AppState>>,
    Path(node_id): Path<String>,
    Json(req): Json<UpdatePermReq>,
) -> impl IntoResponse {
    if let Some(mut tp) = state.trusted_peers.get_mut(&node_id) {
        tp.permission = req.permission;
        let updated = tp.clone();
        drop(tp);
        let _ = state.save_trusted_peer(updated.clone());
        (StatusCode::OK, Json(json!(updated)))
    } else {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "trusted peer not found" })),
        )
    }
}

async fn revoke_trusted_peer(
    State(state): State<Arc<AppState>>,
    Path(node_id): Path<String>,
) -> impl IntoResponse {
    // Serialize against pairing/auth registration so an old code cannot race revocation.
    let _auth_guard = state
        .peer_auth_gate
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    state.rotate_pair_code();
    let removed = state.trusted_peers.remove(&node_id).is_some();
    state.disconnect_trusted_peer(&node_id);
    if let Ok(db) = state.db.lock() {
        let _ = db.delete_trusted_peer(&node_id);
    }
    (
        StatusCode::OK,
        Json(json!({ "revoked": removed, "node_id": node_id })),
    )
}

async fn peer_ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| mesh::handle_inbound_peer_ws(socket, state))
}

// --- M4: Supabase Cloud Sync Endpoints ---

async fn cloud_status(State(state): State<Arc<AppState>>) -> Json<CloudStatus> {
    Json(state.cloud.status())
}

async fn cloud_login(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CloudAuthRequest>,
) -> impl IntoResponse {
    match state.cloud.login(&state, req).await {
        Ok(st) => (StatusCode::OK, Json(json!(st))),
        Err(e) => (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": e.to_string() })),
        ),
    }
}

async fn cloud_signup(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CloudAuthRequest>,
) -> impl IntoResponse {
    match state.cloud.signup(&state, req).await {
        Ok(st) => (StatusCode::OK, Json(json!(st))),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        ),
    }
}

async fn cloud_logout(State(state): State<Arc<AppState>>) -> Json<CloudStatus> {
    Json(state.cloud.logout(&state).await)
}

async fn cloud_sync(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    match state.cloud.sync_once(&state).await {
        Ok(st) => (StatusCode::OK, Json(json!(st))),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        ),
    }
}

// --- M5 & M6: Local Web Config Discovery, Version & Shutdown ---

async fn local_web_config(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| {
            let h = if state.listen_host == "0.0.0.0" {
                "127.0.0.1"
            } else {
                state.listen_host.as_str()
            };
            format!("{h}:{}", state.listen_port)
        });

    let cfg = LianWebConfig {
        version: "1".to_string(),
        mode: WebMode::Local,
        app_version: Some(env!("CARGO_PKG_VERSION").to_string()),
        supabase_url: None,
        supabase_anon_key: None,
        daemon_http_url: Some(format!("http://{host}")),
        daemon_ws_url: Some(format!("ws://{host}/v1/ws")),
        default_locale: None,
        update_manifest_url: None,
    };

    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-cache")],
        Json(cfg),
    )
}

async fn system_version() -> Json<SystemVersionInfo> {
    let web_dir = resolve_web_dir();
    Json(SystemVersionInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        target_triple: current_target_triple().to_string(),
        web_bundle_available: web_dir.is_some(),
        web_dir: web_dir.map(|p| p.to_string_lossy().to_string()),
    })
}

async fn system_shutdown(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let notify = state.shutdown.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        notify.notify_one();
    });
    (
        StatusCode::OK,
        Json(json!({ "ok": true, "shutting_down": true })),
    )
}

async fn serve_local_web(
    State(state): State<Arc<AppState>>,
    method: Method,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let req_path = uri.path();
    if req_path.starts_with("/v1/") {
        if !is_authorized_headers(&method, &headers, &state) {
            return unauthorized_response();
        }
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("route `{req_path}` not found") })),
        )
            .into_response();
    }
    if req_path.starts_with("/api/") {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("route `{req_path}` not found") })),
        )
            .into_response();
    }

    let Some(root) = resolve_web_dir() else {
        let html = format!(
            "<!doctype html><meta charset=\"utf-8\"><title>Lian Daemon</title>\
             <body style=\"font-family:system-ui,sans-serif;max-width:640px;margin:48px auto;padding:0 20px;line-height:1.6\">\
             <h1>Lian 涟 (liand v{})</h1>\
             <p>Daemon API is online. Local Web UI bundle is not installed yet.</p>\
             <p>Build it via <code>cd app &amp;&amp; nsh package --target web -o ~/.lian/web</code> (or set <code>LIAN_WEB_DIR</code>), then reload.</p>\
             <p>API health: <a href=\"/v1/health\">/v1/health</a> · Web config: <a href=\"/api/lian-config.json\">/api/lian-config.json</a></p>\
             </body>",
            env!("CARGO_PKG_VERSION")
        );
        let mut resp = (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            html,
        )
            .into_response();
        if (req_path == "/" || req_path == "/index.html") && is_valid_daemon_host(&headers, &state)
        {
            attach_local_session_cookie(&mut resp, &state.token);
        }
        return resp;
    };

    let rel = req_path.trim_start_matches('/');
    let mut safe_rel = PathBuf::new();
    for comp in std::path::Path::new(rel).components() {
        match comp {
            Component::Normal(part) => safe_rel.push(part),
            Component::CurDir => {}
            _ => {
                return (StatusCode::BAD_REQUEST, "invalid path").into_response();
            }
        }
    }

    let candidate = if safe_rel.as_os_str().is_empty() {
        root.join("index.html")
    } else {
        root.join(&safe_rel)
    };

    let target = if candidate.is_file() {
        candidate
    } else if !rel.contains('.') {
        // SPA fallback for client-side routes
        root.join("index.html")
    } else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };

    let is_index = target.ends_with("index.html");
    let mime = guess_mime(&target);
    let read_target = target.clone();
    match tokio::task::spawn_blocking(move || std::fs::read(&read_target)).await {
        Ok(Ok(bytes)) => {
            let mut resp = (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, mime),
                    (
                        header::CACHE_CONTROL,
                        if is_index {
                            "no-cache"
                        } else {
                            "public, max-age=3600"
                        },
                    ),
                ],
                bytes,
            )
                .into_response();
            if is_index && is_valid_daemon_host(&headers, &state) {
                attach_local_session_cookie(&mut resp, &state.token);
            }
            resp
        }
        _ => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

fn guess_mime(path: &std::path::Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html") => "text/html; charset=utf-8",
        Some("js") | Some("mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("sh") | Some("ps1") | Some("md") | Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

// --- Client WebSocket ---

#[derive(Deserialize, Default)]
struct WsQuery {
    token: Option<String>,
    tier: Option<WsTier>,
}

/// RAII guard tracking whether a WS client is subscribed to `WsTier::Detail`
/// so `active_detail_subscribers` never leaks on disconnect or abort.
struct DetailSubscriberGuard {
    state: Arc<AppState>,
    is_detail: bool,
}

impl DetailSubscriberGuard {
    fn new(state: Arc<AppState>, initial_tier: WsTier) -> Self {
        let is_detail = initial_tier == WsTier::Detail;
        if is_detail {
            state.increment_detail_subscribers();
        }
        Self { state, is_detail }
    }

    fn set_tier(&mut self, tier: WsTier) {
        let want_detail = tier == WsTier::Detail;
        if want_detail && !self.is_detail {
            self.state.increment_detail_subscribers();
            self.is_detail = true;
        } else if !want_detail && self.is_detail {
            self.state.decrement_detail_subscribers();
            self.is_detail = false;
        }
    }
}

impl Drop for DetailSubscriberGuard {
    fn drop(&mut self) {
        if self.is_detail {
            self.state.decrement_detail_subscribers();
            self.is_detail = false;
        }
    }
}

fn build_snapshot_json(state: &AppState, tier: WsTier) -> Utf8Bytes {
    let snapshot = WsServerFrame::Snapshot {
        node: state.node.clone(),
        nodes: state.snapshot_nodes(),
        tasks: state.snapshot_tasks(),
        boards: state.snapshot_boards(),
        sources: state.snapshot_sources(),
        plugins: state.plugins.list_plugins(),
        peers: state.snapshot_peers(),
        cloud: state.cloud.status(),
    };
    serialize_frame_for_tier(&snapshot, tier)
}

async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<WsQuery>,
) -> Response {
    let mut pre_authenticated = false;

    // (a) Authorization: Bearer <token>
    if let Some(bearer) = extract_bearer_token(&headers) {
        if constant_time_eq(bearer, &state.token) {
            pre_authenticated = true;
        } else {
            return unauthorized_response();
        }
    }

    // (b) ?token=<token> query param
    if !pre_authenticated {
        if let Some(ref q_token) = query.token {
            if !q_token.is_empty() {
                if constant_time_eq(q_token, &state.token) {
                    pre_authenticated = true;
                } else {
                    return unauthorized_response();
                }
            }
        }
    }

    // (c) Cookie: lian_local_session=<derived> (only for absent Origin or exact daemon Origin)
    if !pre_authenticated {
        let origin_ok = headers
            .get(header::ORIGIN)
            .map(|o| is_daemon_origin(o, state.listen_port))
            .unwrap_or(true);
        if origin_ok {
            if let Some(cookie_val) = extract_cookie(&headers, LOCAL_SESSION_COOKIE_NAME) {
                let expected = local_session_cookie_value(&state.token);
                if constant_time_eq(cookie_val, &expected) {
                    pre_authenticated = true;
                }
            }
        }
    }

    let initial_tier = query.tier.unwrap_or(WsTier::Detail);

    // (d) Otherwise require first-frame `WsClientFrame::Auth { token }` within 2s
    ws.on_upgrade(move |socket| handle_ws(socket, state, pre_authenticated, initial_tier))
        .into_response()
}

async fn handle_ws(
    socket: WebSocket,
    state: Arc<AppState>,
    pre_authenticated: bool,
    initial_tier: WsTier,
) {
    let (mut sender, mut receiver) = socket.split();

    if !pre_authenticated {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        let mut authed = false;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match tokio::time::timeout(remaining, receiver.next()).await {
                Ok(Some(Ok(Message::Text(txt)))) => {
                    if let Ok(WsClientFrame::Auth { token }) =
                        serde_json::from_str::<WsClientFrame>(&txt)
                    {
                        authed = constant_time_eq(&token, &state.token);
                    }
                    break;
                }
                Ok(Some(Ok(Message::Ping(data)))) => {
                    if sender.send(Message::Pong(data)).await.is_err() {
                        return;
                    }
                }
                Ok(Some(Ok(Message::Pong(_)))) => continue,
                _ => break,
            }
        }
        if !authed {
            let _ = sender.send(Message::Close(None)).await;
            return;
        }
    }

    let mut detail_guard = DetailSubscriberGuard::new(Arc::clone(&state), initial_tier);
    let (tier_tx, tier_rx) = watch::channel(initial_tier);

    // Subscribe to zero-copy serialized broadcast bus BEFORE taking initial Snapshot.
    let mut broadcast_rx = state.serialized_tx.subscribe();

    // Private per-client channel for initial Snapshot, Pong, Subscribe resync, and ActionResult.
    let (priv_tx, mut priv_rx) = mpsc::channel::<Utf8Bytes>(64);
    let initial_snap = build_snapshot_json(&state, initial_tier);
    if priv_tx.try_send(initial_snap).is_err() {
        return;
    }

    let send_state = Arc::clone(&state);
    let mut send_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                biased;
                maybe_priv = priv_rx.recv() => {
                    match maybe_priv {
                        Some(bytes) => {
                            if sender.send(Message::Text(bytes)).await.is_err() {
                                break;
                            }
                        }
                        None => break,
                    }
                }
                recv_res = broadcast_rx.recv() => {
                    match recv_res {
                        Ok(serialized) => {
                            let tier = *tier_rx.borrow();
                            let bytes = serialized.json_for_tier(tier);
                            if sender.send(Message::Text(bytes)).await.is_err() {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(skipped)) => {
                            debug!(
                                "WebSocket client lagged by {} frames; resyncing tier-stripped snapshot",
                                skipped
                            );
                            let tier = *tier_rx.borrow();
                            let snap = build_snapshot_json(&send_state, tier);
                            if sender.send(Message::Text(snap)).await.is_err() {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    });

    loop {
        let msg = tokio::select! {
            _ = &mut send_task => break,
            next_msg = receiver.next() => match next_msg {
                Some(Ok(m)) => m,
                _ => break,
            }
        };

        match msg {
            Message::Text(txt) => {
                if let Ok(cmd) = serde_json::from_str::<WsClientFrame>(&txt) {
                    match cmd {
                        WsClientFrame::Auth { .. } => {}
                        WsClientFrame::Subscribe { tier, space_id: _ } => {
                            detail_guard.set_tier(tier);
                            let _ = tier_tx.send(tier);
                            let snap = build_snapshot_json(&state, tier);
                            let _ = priv_tx.try_send(snap);
                        }
                        WsClientFrame::Ping { ts } => {
                            if let Ok(pong_txt) = serde_json::to_string(&WsServerFrame::Pong { ts })
                            {
                                let _ = priv_tx.try_send(Utf8Bytes::from(pong_txt));
                            }
                        }
                        WsClientFrame::TriggerRefresh { source_id } => {
                            if let Some(src) = state.sources.get(&source_id).map(|s| s.clone()) {
                                let st = Arc::clone(&state);
                                tokio::spawn(async move {
                                    collectors::run_source_once(&st, &src).await;
                                });
                            } else {
                                let st = Arc::clone(&state);
                                tokio::spawn(async move {
                                    let _ = st.plugins.send_refresh(&source_id).await;
                                });
                            }
                        }
                        WsClientFrame::DismissTask { task_id } => {
                            state.remove_task(&task_id);
                        }
                        WsClientFrame::InvokeAction { task_id, action_id } => {
                            let st = Arc::clone(&state);
                            let reply_tx = priv_tx.clone();
                            tokio::spawn(async move {
                                let result =
                                    actions::invoke_action(&st, &task_id, &action_id).await;
                                if let Ok(res_txt) =
                                    serde_json::to_string(&WsServerFrame::ActionResult { result })
                                {
                                    let _ = reply_tx.send(Utf8Bytes::from(res_txt)).await;
                                }
                            });
                        }
                        WsClientFrame::SaveBoard { board } => {
                            let _ = state.save_board(board);
                        }
                        WsClientFrame::SaveSource { source } => {
                            if state.save_source(source.clone()).is_ok() {
                                collectors::cancel_source(&state, &source.id);
                                if source.kind == SourceKind::Cli && source.enabled {
                                    collectors::spawn_cli_source(Arc::clone(&state), source);
                                }
                            }
                        }
                        WsClientFrame::TogglePlugin { plugin_id, enabled } => {
                            let _ = state.plugins.set_enabled(&state, &plugin_id, enabled);
                        }
                        WsClientFrame::AddPeer { mut peer } => {
                            if peer.id.trim().is_empty() {
                                peer.id = format!(
                                    "peer-{}",
                                    &uuid::Uuid::new_v4().simple().to_string()[..8]
                                );
                            }
                            if state.save_peer_metadata_only(peer.clone()).is_ok() && peer.enabled {
                                mesh::spawn_peer_connector(Arc::clone(&state), peer);
                            }
                        }
                        WsClientFrame::RemovePeer { peer_id } => {
                            mesh::stop_peer_connector(&state, &peer_id);
                            state.peers.remove(&peer_id);
                            if let Ok(db) = state.db.lock() {
                                let _ = db.delete_peer(&peer_id);
                            }
                            state.broadcast_nodes();
                        }
                    }
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }

    debug!("WebSocket client disconnected");
    send_task.abort();
    drop(detail_guard);
}
