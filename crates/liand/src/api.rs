use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Component, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, Utf8Bytes, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequest, Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use axum::Router;
use futures_util::{SinkExt, StreamExt};
use lian_core::{
    constant_time_eq, current_target_triple, is_valid_space_slug, now_ms,
    parse_and_validate_space_toml, resolve_web_dir, validate_space_manifest, ActionResult,
    AiRemixRequest, ApproveSpacePermissionsRequest, ArchiveArtifactRequest, ArtifactItem,
    BoardConfig, ClaimFilesRequest, CloudAuthRequest, CloudStatus, DistillContextRequest,
    EmitTaskRequest, ExecSpaceCommandRequest, HandoffRequest, HealthResponse, LianWebConfig,
    NodeInfo, PairInfo, PeerConfig, PeerPermission, PinContextRequest, PluginInfo,
    PublishArtifactRequest, RemixSpaceRequest, ResolveDecisionRequest, SourceConfig, SourceKind,
    SpaceManifest, SystemVersionInfo, TaskItem, TaskStatus, TrustedPeer, ValidateSpaceRequest,
    WebMode, WsClientFrame, WsServerFrame, WsTier,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc};
use tower_http::cors::{AllowOrigin, Any, CorsLayer};
use tracing::debug;

use crate::actions;
use crate::collectors;
use crate::ipc;
use crate::mesh;
use crate::state::{serialize_frame_for_tier, AppState};

/// Lightweight JSON extractor/responder replacing `axum::Json` (avoids `serde_path_to_error` bloat).
pub struct Json<T>(pub T);

impl<S, T> FromRequest<S> for Json<T>
where
    T: serde::de::DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = (StatusCode, String);

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let bytes = axum::body::Bytes::from_request(req, state)
            .await
            .map_err(|e| (StatusCode::BAD_REQUEST, format!("Failed to read body: {e}")))?;
        let val = serde_json::from_slice(&bytes).map_err(|e| {
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                format!("Invalid JSON: {e}"),
            )
        })?;
        Ok(Json(val))
    }
}

impl<T: serde::Serialize> IntoResponse for Json<T> {
    fn into_response(self) -> Response {
        match serde_json::to_vec(&self.0) {
            Ok(bytes) => (
                [(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json"),
                )],
                bytes,
            )
                .into_response(),
            Err(e) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("JSON serialization error: {e}"),
            )
                .into_response(),
        }
    }
}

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
        .route("/v1/artifacts/{id}/open", post(open_artifact))
        .route("/v1/artifacts/{id}/content", get(artifact_content))
        .route("/v1/decisions/{id}/resolve", post(resolve_decision))
        .route("/v1/tasks/{id}", delete(delete_task))
        .route(
            "/v1/tasks/{id}/actions/{action_id}",
            post(invoke_task_action),
        )
        .route("/v1/hooks/{provider}", post(ingest_hook))
        .route("/v1/otlp/traces", post(crate::otlp::traces))
        .route("/v1/otlp/metrics", post(crate::otlp::metrics))
        .route("/v1/guardrails/status", get(guardrails_status))
        .route("/v1/guardrails/config", put(configure_guardrails))
        .route("/v1/onboarding/detect", get(crate::onboarding::detect))
        .route("/v1/onboarding/apply", post(crate::onboarding::apply))
        // V2 Phase 2: Spaces, Explore and local context (all behind require_local_auth).
        .route("/v1/spaces", get(list_spaces))
        .route("/v1/spaces/validate", post(validate_space))
        .route("/v1/spaces/remix", post(remix_space))
        .route(
            "/v1/spaces/{id}",
            get(get_space).put(save_space).delete(delete_space),
        )
        .route("/v1/spaces/{id}/approve", post(approve_space))
        .route("/v1/spaces/{id}/exec", post(exec_space))
        .route("/v1/spaces/{id}/export", get(export_space))
        .route("/v1/spaces/{id}/ai-remix", post(ai_remix_space))
        .route("/v1/spaces/{id}/rollback", post(rollback_space))
        .route("/v1/explore", get(list_explore))
        .route("/v1/explore/agents", get(remix_agents))
        .route("/v1/explore/ai-remix/cancel", post(cancel_ai_remix))
        .route("/v1/context/distill", post(distill_context))
        .route("/v1/context/capsules", get(list_capsules))
        .route("/v1/context/capsules/{id}", get(get_capsule))
        .route("/v1/context/handoff", post(handoff_context))
        .route("/v1/context/memory", get(read_context_memory))
        .route("/v1/context/pin", post(pin_context))
        .route(
            "/v1/context/claims",
            get(list_context_claims).post(claim_context_files),
        )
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
    let mut ctx = ring::digest::Context::new(&ring::digest::SHA256);
    ctx.update(b"lian-local-session-v1:");
    ctx.update(token.as_bytes());
    let digest = ctx.finish();
    let mut hex = String::with_capacity(64);
    for b in digest.as_ref() {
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

    let mut task = TaskItem {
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

    let failure_payload = task.payload.clone();
    state
        .guardrails
        .record_hook_failure(&mut task, &failure_payload);
    state.upsert_task(task.clone());
    let task = state
        .tasks
        .get(&task.id)
        .map(|t| t.value().clone())
        .unwrap_or(task);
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
            inferred: false,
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

fn find_artifact(state: &AppState, id: &str) -> Option<ArtifactItem> {
    state
        .tasks
        .iter()
        .find_map(|task| task.artifacts.iter().find(|a| a.id == id).cloned())
}

fn artifact_local_path(artifact: &ArtifactItem) -> Option<PathBuf> {
    let uri = artifact.uri.as_deref()?.trim();
    if uri.is_empty() || uri.contains('\0') {
        return None;
    }
    if uri
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:"))
    {
        let url = reqwest::Url::parse(uri).ok()?;
        if url
            .host_str()
            .is_some_and(|host| !host.is_empty() && host != "localhost")
        {
            return None;
        }
        return url.to_file_path().ok();
    }
    // Reject every URI scheme, while retaining raw Windows drive paths.
    if let Some((scheme, rest)) = uri.split_once(':') {
        let drive = scheme.len() == 1
            && scheme.as_bytes()[0].is_ascii_alphabetic()
            && rest.starts_with(['/', '\\']);
        if !drive
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        {
            return None;
        }
    }
    Some(PathBuf::from(uri))
}

async fn open_artifact(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Json<Value> {
    let Some(artifact) = find_artifact(&state, &id) else {
        return Json(json!({"ok": false, "message": "Artifact not found"}));
    };
    let display = artifact
        .uri
        .clone()
        .unwrap_or_else(|| "(no local file attached)".into());
    let Some(path) = artifact_local_path(&artifact) else {
        return Json(
            json!({"ok": false, "message": format!("Local file not found at {display}; attach an existing local path or file:// URI")}),
        );
    };
    let checked = tokio::task::spawn_blocking(move || path.canonicalize()).await;
    let path = match checked {
        Ok(Ok(path)) => path,
        _ => {
            return Json(
                json!({"ok": false, "message": format!("Local file not found at {display}")}),
            )
        }
    };
    // cmd still parses metacharacters even with argv; refuse expansion/control characters.
    #[cfg(windows)]
    if path
        .to_string_lossy()
        .contains(['%', '!', '^', '&', '|', '<', '>', '"', '\r', '\n'])
    {
        return Json(
            json!({"ok": false, "message": format!("Could not safely open {} with the Windows file opener", path.display())}),
        );
    }
    // argv only: Windows start requires an empty title before the quoted path argument.
    #[cfg(windows)]
    let mut command = {
        let mut command = tokio::process::Command::new("cmd");
        command.args(["/D", "/V:OFF", "/C", "start", ""]);
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = tokio::process::Command::new("open");
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = tokio::process::Command::new("xdg-open");
    #[cfg(not(any(unix, windows)))]
    return Json(json!({"ok": false, "message": "Local file opening is not supported on this OS"}));
    #[cfg(any(unix, windows))]
    {
        command
            .arg(&path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        match command.spawn() {
            Ok(mut child) => {
                tokio::spawn(async move {
                    let _ = child.wait().await;
                });
                Json(json!({"ok": true, "message": format!("Opened {}", path.display())}))
            }
            Err(error) => Json(
                json!({"ok": false, "message": format!("Could not open {}: {error}", path.display())}),
            ),
        }
    }
}

fn read_artifact_content(artifact: &ArtifactItem) -> Value {
    use std::io::Read as _;
    const LIMIT: u64 = 65_536;
    if let Some(path) = artifact_local_path(artifact).and_then(|path| path.canonicalize().ok()) {
        if path.is_file() {
            let read = (|| -> std::io::Result<_> {
                let mut options = std::fs::OpenOptions::new();
                options.read(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.custom_flags(libc::O_NONBLOCK);
                }
                let file = options.open(&path)?;
                let metadata = file.metadata()?;
                if !metadata.is_file() {
                    return Err(std::io::Error::other("Artifact path is not a regular file"));
                }
                let mut bytes = Vec::new();
                file.take(LIMIT).read_to_end(&mut bytes)?;
                Ok((
                    String::from_utf8_lossy(&bytes).into_owned(),
                    metadata.len() > LIMIT,
                ))
            })();
            return match read {
                Ok((content, truncated)) => {
                    json!({"ok": true, "content": content, "truncated": truncated, "path": path.to_string_lossy()})
                }
                Err(error) => {
                    json!({"ok": false, "error": format!("Could not read local artifact: {error}")})
                }
            };
        }
    }
    if let Some(text) = artifact
        .preview
        .as_ref()
        .and_then(|preview| preview.get("text"))
        .and_then(Value::as_str)
    {
        json!({"ok": true, "content": text, "truncated": false, "path": null})
    } else {
        json!({"ok": false, "error": "No local file attached to this artifact"})
    }
}

async fn artifact_content(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    let Some(artifact) = find_artifact(&state, &id) else {
        return Json(json!({"ok": false, "error": "Artifact not found"})).into_response();
    };
    blocking_json(move || Ok(read_artifact_content(&artifact))).await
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
    let guardrail_pause = req.option_id == "pause"
        && task
            .decision
            .as_ref()
            .is_some_and(|d| d.id.starts_with("guardrail:"));
    let focus_message = if req.option_id == "focus" || guardrail_pause {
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
        task.status = if guardrail_pause {
            // Focus is not a process-control primitive: the human pauses the agent in its terminal.
            TaskStatus::WaitingInput
        } else if dismissing || option.is_some_and(|o| o.danger) {
            TaskStatus::Idle
        } else {
            TaskStatus::Running
        };
        task.severity = task.status.default_severity();
        task.badge = task.status.as_str().into();
        let resolution = format!(
            "{} — {}{}",
            decision.question,
            req.option_id,
            req.note
                .as_deref()
                .map(|n| format!(" ({})", n.chars().take(512).collect::<String>()))
                .unwrap_or_default()
        );
        if !task.payload.is_object() {
            task.payload = json!({});
        }
        if !task.payload.get("_meta").is_some_and(Value::is_object) {
            task.payload["_meta"] = json!({});
        }
        task.payload["_meta"]["decision_resolution"] = json!(resolution);
        task.payload["_meta"]["decision_resolved_at"] = json!(now_ms());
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
    let mut message = if guardrail_pause {
        "Focused terminal — pause or inspect the agent there".into()
    } else {
        format!("Resolved decision with `{}`", req.option_id)
    };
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
    let name = provider.clone();
    match tokio::task::spawn_blocking(move || ipc::dispatch_hook(&state, &provider, body)).await {
        Ok(true) => (StatusCode::OK, Json(json!({ "ok": true }))),
        Ok(false) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": format!("unknown provider: {name}") })),
        ),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": error.to_string() })),
        ),
    }
}

fn local_guardrails_status(state: &AppState) -> crate::guardrails::GuardrailsStatus {
    let active_alerts = state
        .tasks
        .iter()
        .filter(|task| {
            task.node_id == state.node.node_id
                && task
                    .decision
                    .as_ref()
                    .is_some_and(|decision| decision.id.starts_with("guardrail:"))
        })
        .count();
    let status = state.guardrails.status(active_alerts);
    // Status/config can roll the ledger or clear its latch without a task mutation.
    if state.guardrails.has_dirty_cost() {
        let _guard = state
            .db_flush_gate
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        state.db_flush_gate.1.notify_one();
    }
    status
}

async fn guardrails_status(
    State(state): State<Arc<AppState>>,
) -> Json<crate::guardrails::GuardrailsStatus> {
    Json(local_guardrails_status(&state))
}

async fn configure_guardrails(
    State(state): State<Arc<AppState>>,
    Json(patch): Json<Value>,
) -> Response {
    let worker = Arc::clone(&state);
    match tokio::task::spawn_blocking(move || {
        let db = worker.db.lock().unwrap_or_else(|e| e.into_inner());
        worker.guardrails.configure(&db, &patch)
    })
    .await
    {
        Ok(Ok(())) => Json(local_guardrails_status(&state)).into_response(),
        Ok(Err(error)) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": error.to_string()})),
        )
            .into_response(),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": error.to_string()})),
        )
            .into_response(),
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

// --- V2 Phase 2: Spaces, Explore and Context ---

fn operation_json<T: serde::Serialize>(result: anyhow::Result<T>) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": error.to_string() })),
        )
            .into_response(),
    }
}

async fn blocking_json<T, F>(operation: F) -> Response
where
    T: serde::Serialize + Send + 'static,
    F: FnOnce() -> anyhow::Result<T> + Send + 'static,
{
    match tokio::task::spawn_blocking(operation).await {
        Ok(result) => operation_json(result),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
            .into_response(),
    }
}

fn invalid_slug() -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": "Invalid Space/capsule slug" })),
    )
        .into_response()
}

async fn list_spaces(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    Json(state.spaces.list())
}
async fn get_space(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    if !is_valid_space_slug(&id) {
        return invalid_slug();
    }
    match state.spaces.get(&id) {
        Some(space) => Json(space).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Space not found" })),
        )
            .into_response(),
    }
}
async fn save_space(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(manifest): Json<SpaceManifest>,
) -> Response {
    if !is_valid_space_slug(&id) {
        return invalid_slug();
    }
    if manifest.id != id {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Manifest id must match route id" })),
        )
            .into_response();
    }
    blocking_json(move || state.spaces.save_manifest(&state, manifest)).await
}
async fn delete_space(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    if !is_valid_space_slug(&id) {
        return invalid_slug();
    }
    match tokio::task::spawn_blocking(move || {
        state.spaces.delete_space(&state, &id).map(|ok| (ok, id))
    })
    .await
    {
        Ok(Ok((ok, id))) => (
            if ok {
                StatusCode::OK
            } else {
                StatusCode::NOT_FOUND
            },
            Json(json!({ "ok": ok, "id": id })),
        )
            .into_response(),
        Ok(Err(error)) => operation_json::<Value>(Err(error)),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    }
}
async fn validate_space(Json(req): Json<ValidateSpaceRequest>) -> Response {
    let report = if let Some(raw) = req.toml {
        parse_and_validate_space_toml(&raw, &req.baseline_exec).1
    } else if let Some(manifest) = req.manifest {
        validate_space_manifest(&manifest, &req.baseline_exec)
    } else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Provide toml or manifest" })),
        )
            .into_response();
    };
    Json(report).into_response()
}
async fn approve_space(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<ApproveSpacePermissionsRequest>,
) -> Response {
    if !is_valid_space_slug(&id) {
        return invalid_slug();
    }
    blocking_json(move || state.spaces.approve_permissions(&state, &id, req)).await
}
async fn exec_space(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<ExecSpaceCommandRequest>,
) -> Response {
    // Invalid ids also flow through the denied/audited result; never construct a filesystem path.
    // Audit SQLite writes and the spawn-time allowlist gate stay off Tokio workers.
    match tokio::task::spawn_blocking(move || {
        tokio::runtime::Handle::current().block_on(state.spaces.exec_command(&state, &id, req))
    })
    .await
    {
        Ok(result) => (
            if result.blocked {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::OK
            },
            Json(result),
        )
            .into_response(),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response(),
    }
}
async fn export_space(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    if !is_valid_space_slug(&id) {
        return invalid_slug();
    }
    blocking_json(move || state.spaces.export_space(&id)).await
}
async fn list_explore(
    State(state): State<Arc<AppState>>,
    Query(query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    Json(state.explore.list_catalog(
        &state,
        query.get("q").map(String::as_str),
        query.get("category").map(String::as_str),
    ))
}
async fn remix_agents() -> Response {
    blocking_json(|| Ok(json!({"agents": crate::explore::detect_available_remix_agents()}))).await
}

#[derive(Deserialize)]
struct CancelAiRemixRequest {
    job_id: String,
}
async fn cancel_ai_remix(
    State(state): State<Arc<AppState>>,
    Json(req): Json<CancelAiRemixRequest>,
) -> Response {
    blocking_json(move || {
        Ok(json!({"ok": true, "cancelled": state.explore.cancel_ai_remix(&req.job_id)}))
    })
    .await
}

async fn rollback_space(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    if !is_valid_space_slug(&id) {
        return invalid_slug();
    }
    blocking_json(move || {
        Ok(match state.spaces.rollback_space(&state, &id)? {
            Some(space) => json!({"ok": true, "space": space}),
            None => json!({"ok": false, "error": "No previous revision available for rollback"}),
        })
    })
    .await
}

async fn remix_space(
    State(state): State<Arc<AppState>>,
    Json(req): Json<RemixSpaceRequest>,
) -> Response {
    blocking_json(move || state.explore.remix_space(&state, req)).await
}
async fn ai_remix_space(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<AiRemixRequest>,
) -> Response {
    if !is_valid_space_slug(&id) {
        return invalid_slug();
    }
    // Local AI edits are rare long-lived jobs: their staging/swap I/O never blocks an async worker.
    blocking_json(move || {
        tokio::runtime::Handle::current().block_on(state.explore.ai_remix_space(&state, &id, req))
    })
    .await
}
async fn distill_context(
    State(state): State<Arc<AppState>>,
    Json(req): Json<DistillContextRequest>,
) -> Response {
    operation_json(state.context.distill_task(&state, req).await)
}
async fn list_capsules(
    State(state): State<Arc<AppState>>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let id = query.get("space_id").map(String::as_str);
    if id.is_some_and(|id| !is_valid_space_slug(id)) {
        return invalid_slug();
    }
    let mut capsules = state.context.list_capsules(id);
    if let Some(task_id) = query.get("task_id") {
        capsules.retain(|capsule| capsule.origin_task_id == *task_id);
    }
    Json(capsules).into_response()
}
async fn get_capsule(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    if !is_valid_space_slug(&id) {
        return invalid_slug();
    }
    match state.context.get_capsule(&id) {
        Some(capsule) => Json(capsule).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Capsule not found" })),
        )
            .into_response(),
    }
}
async fn handoff_context(
    State(state): State<Arc<AppState>>,
    Json(req): Json<HandoffRequest>,
) -> Response {
    operation_json(state.context.handoff(&state, req).await)
}
async fn read_context_memory(
    State(state): State<Arc<AppState>>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    // The shared-brain RPC always returns SpaceContextSnapshot, including when omitted.
    let id = query
        .get("space_id")
        .map(String::as_str)
        .unwrap_or("default");
    operation_json(state.context.read_space_context(id))
}
async fn pin_context(
    State(state): State<Arc<AppState>>,
    Json(req): Json<PinContextRequest>,
) -> Response {
    blocking_json(move || state.context.pin_note(&state, req)).await
}
async fn list_context_claims(
    State(state): State<Arc<AppState>>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let id = query.get("space_id").map(String::as_str);
    if id.is_some_and(|id| !is_valid_space_slug(id)) {
        return invalid_slug();
    }
    Json(state.context.list_claims(id)).into_response()
}
async fn claim_context_files(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ClaimFilesRequest>,
) -> Response {
    operation_json(state.context.claim_files(&state, req))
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

#[cfg(test)]
mod artifact_tests {
    use super::*;

    #[test]
    fn local_content_is_bounded_and_remote_uris_use_preview_only() {
        let mut artifact: ArtifactItem = serde_json::from_value(json!({
            "id": "file", "task_id": "task", "kind": "file", "title": "Result", "created_at": 1,
            "uri": "https://example.invalid/report", "preview": {"text": "Preview"}
        }))
        .unwrap();
        assert!(!artifact.inferred);
        assert!(artifact_local_path(&artifact).is_none());
        assert_eq!(read_artifact_content(&artifact)["content"], "Preview");
        let path = std::env::temp_dir().join(format!("lian-artifact-{}.txt", uuid::Uuid::new_v4()));
        std::fs::write(&path, vec![b'x'; 65_537]).unwrap();
        artifact.uri = Some(reqwest::Url::from_file_path(&path).unwrap().to_string());
        let content = read_artifact_content(&artifact);
        assert_eq!(content["content"].as_str().unwrap().len(), 65_536);
        assert_eq!(content["truncated"], true);
        artifact.uri = Some(path.to_string_lossy().into_owned());
        assert_eq!(artifact_local_path(&artifact).unwrap(), path);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(read_artifact_content(&artifact)["content"], "Preview");
        artifact.preview = None;
        assert_eq!(
            read_artifact_content(&artifact)["error"],
            "No local file attached to this artifact"
        );
    }
}

// --- Client WebSocket ---

#[derive(Deserialize, Default)]
struct WsQuery {
    token: Option<String>,
    tier: Option<WsTier>,
    space_id: Option<String>,
}

// The writer owns subscription changes so a queued snapshot and subsequent events
// always use the same scope, rather than racing an independently updated watch value.
enum WsPrivateMessage {
    Text(Utf8Bytes),
    Subscribe {
        tier: WsTier,
        space_id: Option<String>,
    },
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

fn task_matches_space(task: &TaskItem, space: &SpaceManifest) -> bool {
    if task.space_id.as_deref() == Some(space.id.as_str()) {
        return true;
    }
    let source_matches = |id: &String| {
        id == "*"
            || id == &task.source_id
            || task
                .source_id
                .strip_prefix(id)
                .is_some_and(|suffix| suffix.starts_with('.') || suffix.starts_with(':'))
    };
    space.permissions.observe.iter().any(source_matches)
        || space.sources.iter().any(|source| {
            source.kind == "selector"
                && (source.source_ids.iter().any(source_matches)
                    || source
                        .kinds
                        .iter()
                        .any(|kind| kind == "*" || kind == &task.kind)
                    || source
                        .tags
                        .iter()
                        .any(|tag| tag == "*" || task.matches_tag(tag)))
        })
}

fn build_snapshot_json(
    state: &AppState,
    tier: WsTier,
    space_id: Option<&str>,
) -> (Utf8Bytes, HashSet<String>, Option<SpaceManifest>) {
    let space = space_id
        .and_then(|id| state.spaces.get(id))
        .map(|space| space.manifest);
    let mut tasks = state.snapshot_tasks();
    let visible_ids = if space_id.is_some() {
        tasks.retain(|task| {
            space
                .as_ref()
                .is_some_and(|space| task_matches_space(task, space))
        });
        tasks.iter().map(|task| task.id.clone()).collect()
    } else {
        HashSet::new()
    };
    let snapshot = WsServerFrame::Snapshot {
        node: state.node.clone(),
        nodes: state.snapshot_nodes(),
        tasks,
        boards: state.snapshot_boards(),
        sources: state.snapshot_sources(),
        plugins: state.plugins.list_plugins(),
        spaces: state.spaces.list(),
        peers: state.snapshot_peers(),
        cloud: state.cloud.status(),
    };
    (
        serialize_frame_for_tier(&snapshot, tier),
        visible_ids,
        space,
    )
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

    if let Some(id) = &query.space_id {
        if !is_valid_space_slug(id) {
            return invalid_slug();
        }
        // First-frame authentication must complete before exposing whether a Space exists.
        if pre_authenticated && state.spaces.get(id).is_none() {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "Space not found" })),
            )
                .into_response();
        }
    }
    let initial_tier = query.tier.unwrap_or(WsTier::Detail);

    // (d) Otherwise require first-frame `WsClientFrame::Auth { token }` within 2s
    ws.on_upgrade(move |socket| {
        handle_ws(
            socket,
            state,
            pre_authenticated,
            initial_tier,
            query.space_id,
        )
    })
    .into_response()
}

async fn handle_ws(
    socket: WebSocket,
    state: Arc<AppState>,
    pre_authenticated: bool,
    initial_tier: WsTier,
    initial_space_id: Option<String>,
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

    if initial_space_id
        .as_ref()
        .is_some_and(|id| state.spaces.get(id).is_none())
    {
        let _ = sender.send(Message::Close(None)).await;
        return;
    }

    let mut detail_guard = DetailSubscriberGuard::new(Arc::clone(&state), initial_tier);

    // Subscribe to zero-copy serialized broadcast bus BEFORE taking initial Snapshot.
    let mut broadcast_rx = state.serialized_tx.subscribe();

    // Private per-client channel for initial Snapshot, Pong, Subscribe resync, and ActionResult.
    let (priv_tx, mut priv_rx) = mpsc::channel::<WsPrivateMessage>(64);
    if priv_tx
        .try_send(WsPrivateMessage::Subscribe {
            tier: initial_tier,
            space_id: initial_space_id,
        })
        .is_err()
    {
        return;
    }

    let send_state = Arc::clone(&state);
    let mut send_task = tokio::spawn(async move {
        let mut tier = initial_tier;
        let mut space_id = None;
        let mut space = None;
        let mut visible_ids = HashSet::new();
        loop {
            tokio::select! {
                biased;
                maybe_priv = priv_rx.recv() => {
                    let bytes = match maybe_priv {
                        Some(WsPrivateMessage::Text(bytes)) => bytes,
                        Some(WsPrivateMessage::Subscribe { tier: next_tier, space_id: next_id }) => {
                            tier = next_tier;
                            space_id = next_id;
                            let (bytes, ids, manifest) = build_snapshot_json(&send_state, tier, space_id.as_deref());
                            visible_ids = ids;
                            space = manifest;
                            bytes
                        }
                        None => break,
                    };
                    if sender.send(Message::Text(bytes)).await.is_err() {
                        break;
                    }
                }
                recv_res = broadcast_rx.recv() => {
                    match recv_res {
                        Ok(serialized) => {
                            let mut replacement = None;
                            if let Some(scope_id) = &space_id {
                                match serialized.frame() {
                                    WsServerFrame::TaskUpsert { task } => {
                                        if space.as_ref().is_some_and(|space| task_matches_space(task, space)) {
                                            visible_ids.insert(task.id.clone());
                                        } else if visible_ids.remove(&task.id) {
                                            replacement = Some(serialize_frame_for_tier(
                                                &WsServerFrame::TaskRemove { id: task.id.clone() }, tier,
                                            ));
                                        } else {
                                            continue;
                                        }
                                    }
                                    WsServerFrame::TaskRemove { id } => {
                                        if !visible_ids.remove(id) {
                                            continue;
                                        }
                                    }
                                    WsServerFrame::CapsuleCreated { capsule } => {
                                        if capsule.space_id.as_ref() != Some(scope_id)
                                            && !visible_ids.contains(&capsule.origin_task_id) {
                                            continue;
                                        }
                                    }
                                    WsServerFrame::ActionResult { result } => {
                                        if !visible_ids.contains(&result.task_id) {
                                            continue;
                                        }
                                    }
                                    WsServerFrame::SpaceUpdated { space: updated } if &updated.manifest.id == scope_id => {
                                        let (bytes, ids, manifest) = build_snapshot_json(&send_state, tier, Some(scope_id));
                                        visible_ids = ids;
                                        space = manifest;
                                        replacement = Some(bytes);
                                    }
                                    WsServerFrame::SpaceRemoved { id } if id == scope_id => {
                                        let (bytes, ids, manifest) = build_snapshot_json(&send_state, tier, Some(scope_id));
                                        visible_ids = ids;
                                        space = manifest;
                                        replacement = Some(bytes);
                                    }
                                    _ => {}
                                }
                            }
                            let bytes = replacement.unwrap_or_else(|| serialized.json_for_tier(tier));
                            if sender.send(Message::Text(bytes)).await.is_err() {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(skipped)) => {
                            debug!(
                                "WebSocket client lagged by {} frames; resyncing tier-stripped snapshot",
                                skipped
                            );
                            let (snap, ids, manifest) = build_snapshot_json(&send_state, tier, space_id.as_deref());
                            visible_ids = ids;
                            space = manifest;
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
                        WsClientFrame::Subscribe { tier, space_id } => {
                            // Invalid or unknown scopes never degrade into an unfiltered feed.
                            if space_id.as_ref().is_some_and(|id| {
                                !is_valid_space_slug(id) || state.spaces.get(id).is_none()
                            }) {
                                break;
                            }
                            detail_guard.set_tier(tier);
                            if priv_tx
                                .send(WsPrivateMessage::Subscribe { tier, space_id })
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        WsClientFrame::Ping { ts } => {
                            if let Ok(pong_txt) = serde_json::to_string(&WsServerFrame::Pong { ts })
                            {
                                let _ = priv_tx
                                    .try_send(WsPrivateMessage::Text(Utf8Bytes::from(pong_txt)));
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
                                    let _ = reply_tx
                                        .send(WsPrivateMessage::Text(Utf8Bytes::from(res_txt)))
                                        .await;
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
