use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Component, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, Utf8Bytes, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequest, FromRequestParts, RawPathParams, Request, State};
use axum::http::request::Parts;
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
    BoardConfig, ClaimFilesRequest, CloudAuthRequest, CloudStatus, CreateReceiptRequest,
    DistillContextRequest, EmitTaskRequest, ExecSpaceCommandRequest, HandoffRequest,
    HealthResponse, LianWebConfig, NodeInfo, PairInfo, PeerConfig, PeerPermission,
    PinContextRequest, PluginInfo, PublishArtifactRequest, RemixSpaceRequest, SourceConfig,
    SourceKind, SpaceManifest, SystemVersionInfo, TaskItem, TaskStatus, TrustedPeer,
    ValidateSpaceRequest, WebMode, WsClientFrame, WsServerFrame, WsTier,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc};
use tracing::debug;

use crate::actions;
use crate::approvals::{self, ApprovalKind, ApprovalVerdict};
use crate::collectors;
use crate::ipc;
use crate::mesh;
use crate::state::{serialize_frame_for_tier, AppState};

/// Lightweight JSON extractor/responder replacing `axum::Json` (avoids `serde_path_to_error` bloat).
pub struct Json<T>(pub T);

async fn read_json_body(req: Request) -> Result<axum::body::Bytes, (StatusCode, String)> {
    axum::body::to_bytes(req.into_body(), 2 * 1024 * 1024)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("Failed to read body: {e}")))
}

fn json_bytes_response(res: Result<Vec<u8>, serde_json::Error>) -> Response {
    match res {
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

fn invalid_json_err(e: serde_json::Error) -> (StatusCode, String) {
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        format!("Invalid JSON: {e}"),
    )
}

impl<S, T> FromRequest<S> for Json<T>
where
    T: serde::de::DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = (StatusCode, String);

    async fn from_request(req: Request, _state: &S) -> Result<Self, Self::Rejection> {
        let bytes = read_json_body(req).await?;
        // Parse once into the shared JSON representation, not one text parser per RPC type.
        let value: Value = serde_json::from_slice(&bytes).map_err(invalid_json_err)?;
        let val = serde_json::from_value(value).map_err(invalid_json_err)?;
        Ok(Json(val))
    }
}

/// Zero-serde path extractor replacing `axum::extract::Path` (avoids `PathDeserializer` bloat).
struct Path<T>(T);

fn percent_decode_path(input: &str) -> Result<String, (StatusCode, &'static str)> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).map_err(|_| (StatusCode::BAD_REQUEST, "Invalid UTF-8 in path parameter"))
}

impl<S: Send + Sync> FromRequestParts<S> for Path<String> {
    type Rejection = (StatusCode, &'static str);

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let raw = RawPathParams::from_request_parts(parts, state)
            .await
            .map_err(|_| (StatusCode::BAD_REQUEST, "Invalid path parameters"))?;
        let (_, val) = raw
            .iter()
            .next()
            .ok_or((StatusCode::BAD_REQUEST, "Missing path parameter"))?;
        Ok(Path(percent_decode_path(val)?))
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Path<(String, String)> {
    type Rejection = (StatusCode, &'static str);

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let raw = RawPathParams::from_request_parts(parts, state)
            .await
            .map_err(|_| (StatusCode::BAD_REQUEST, "Invalid path parameters"))?;
        let mut iter = raw.iter();
        let (_, first) = iter
            .next()
            .ok_or((StatusCode::BAD_REQUEST, "Missing path parameter"))?;
        let (_, second) = iter
            .next()
            .ok_or((StatusCode::BAD_REQUEST, "Missing second path parameter"))?;
        Ok(Path((
            percent_decode_path(first)?,
            percent_decode_path(second)?,
        )))
    }
}

impl<T: serde::Serialize> IntoResponse for Json<T> {
    fn into_response(self) -> Response {
        json_bytes_response(serde_json::to_vec(&self.0))
    }
}

const LOCAL_SESSION_COOKIE_NAME: &str = "lian_local_session";
const WS_MESSAGE_LIMIT: usize = 1024 * 1024;
const WS_WRITE_TIMEOUT: Duration = Duration::from_secs(10);

/// Kept per daemon, not per router. The full bounded set is compared without an early match exit.
#[derive(Default)]
pub(crate) struct WebBootstrapTokens(Vec<(String, std::time::Instant)>);

impl WebBootstrapTokens {
    fn issue(&mut self) -> (String, i64) {
        let now = std::time::Instant::now();
        self.0.retain(|(_, expiry)| *expiry > now);
        if self.0.len() >= 32 {
            self.0.remove(0);
        }
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        self.0.push((token.clone(), now + Duration::from_secs(60)));
        (token, now_ms().saturating_add(60_000))
    }

    fn consume(&mut self, token: &str) -> bool {
        let now = std::time::Instant::now();
        let mut matched = None;
        for (index, (pending, expiry)) in self.0.iter().enumerate() {
            let equal = constant_time_eq(pending, token);
            if equal && *expiry > now {
                matched = Some(index);
            }
        }
        let valid = matched.is_some();
        if let Some(index) = matched {
            self.0.remove(index);
        }
        self.0.retain(|(_, expiry)| *expiry > now);
        valid
    }
}

pub fn build_router(state: Arc<AppState>) -> Router {
    let protected_v1 = Router::new()
        .route("/v1/tasks", get(list_tasks))
        .route("/v1/tasks/emit", post(emit_task))
        .route("/v1/tasks/focus-waiting", post(focus_next_waiting))
        .route("/v1/tasks/{id}/raw", get(get_task_raw))
        .route("/v1/web/bootstrap", post(issue_web_bootstrap))
        .route("/v1/artifacts/file", get(artifact_file))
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
        .route("/v1/hooks/claude-code/permission", post(wave2_post))
        .route("/v1/hooks/acp", post(wave2_post))
        .route("/v1/acp/connect", post(wave2_post))
        .route("/v1/acp/sessions", get(acp_sessions))
        .route("/v1/receipts", post(wave2_post))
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
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            v1_cors_middleware,
        ));

    let public_config_router = Router::new()
        .route("/api/lian-config.json", get(local_web_config))
        .route("/.well-known/lian-cloud.json", get(local_web_config))
        .layer(middleware::from_fn(public_cors_middleware));

    Router::new()
        .merge(v1_router)
        .merge(public_config_router)
        .route("/api/bootstrap", post(exchange_daemon_token))
        // Static hosting never grants credentials; browser auth requires an explicit exchange.
        .fallback(serve_local_web)
        .with_state(state)
}

async fn v1_cors_middleware(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    let origin = req.headers().get(header::ORIGIN).cloned();
    let allowed = origin
        .as_ref()
        .is_some_and(|o| is_daemon_origin(o, state.listen_port));
    let mut res = if req.method() == Method::OPTIONS {
        StatusCode::NO_CONTENT.into_response()
    } else {
        next.run(req).await
    };
    let headers = res.headers_mut();
    headers.append(header::VARY, HeaderValue::from_static("origin"));
    if allowed {
        if let Some(origin) = origin {
            headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
                HeaderValue::from_static("true"),
            );
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_METHODS,
                HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE, OPTIONS"),
            );
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_HEADERS,
                HeaderValue::from_static("authorization, content-type, accept"),
            );
        }
    }
    res
}

async fn public_cors_middleware(req: Request, next: Next) -> Response {
    let mut res = if req.method() == Method::OPTIONS {
        StatusCode::NO_CONTENT.into_response()
    } else {
        next.run(req).await
    };
    let headers = res.headers_mut();
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, OPTIONS"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("accept, content-type"),
    );
    res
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
    false
}

/// A loopback alias on the same port is not the same origin as the request Host.
fn has_matching_origin(headers: &HeaderMap, state: &AppState) -> bool {
    if !is_valid_daemon_host(headers, state) {
        return false;
    }
    let mut origins = headers.get_all(header::ORIGIN).iter();
    let Some(origin) = origins.next() else {
        return false;
    };
    if origins.next().is_some() || !is_daemon_origin(origin, state.listen_port) {
        return false;
    }
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let Ok(expected) = url::Url::parse(&format!("http://{host}")) else {
        return false;
    };
    let Ok(actual) = url::Url::parse(origin.to_str().unwrap_or_default()) else {
        return false;
    };
    expected.origin() == actual.origin()
}

async fn issue_web_bootstrap(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    // Cookie auth is intentionally insufficient for minting transferable bootstrap credentials.
    if !extract_bearer_token(&headers).is_some_and(|token| constant_time_eq(token, &state.token)) {
        return unauthorized_response();
    }
    let (token, expires_at) = state
        .web_bootstrap
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .issue();
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "bootstrap_token": token, "expires_at": expires_at
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct DaemonTokenExchange {
    token: String,
}

async fn exchange_daemon_token(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<DaemonTokenExchange>,
) -> Response {
    if !has_matching_origin(&headers, &state) || !constant_time_eq(&req.token, &state.token) {
        return unauthorized_response();
    }
    let mut response = (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"ok": true})),
    )
        .into_response();
    attach_local_session_cookie(&mut response, &state.token);
    response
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
            let origin_matches = has_matching_origin(headers, state);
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

/// Lightweight query parser replacing `axum::extract::Query` (avoids `serde_path_to_error` bloat).
fn parse_query(uri: &Uri) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(raw) = uri.query() else {
        return map;
    };
    for pair in raw.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(percent_decode_query(k), percent_decode_query(v));
    }
    map
}

fn percent_decode_query(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

async fn list_tasks(State(state): State<Arc<AppState>>, uri: Uri) -> Json<Vec<TaskItem>> {
    let q = parse_query(&uri);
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

/// One canonical path for open, text preview, and the authenticated file bridge.
fn artifact_local_path(artifact: &ArtifactItem) -> Option<PathBuf> {
    let preview = artifact.preview.as_ref();
    [
        artifact.uri.as_deref(),
        preview.and_then(|p| p.get("path")).and_then(Value::as_str),
        preview
            .and_then(|p| p.get("image_path"))
            .and_then(Value::as_str),
    ]
    .into_iter()
    .flatten()
    .filter_map(local_path_value)
    .find_map(|path| path.canonicalize().ok())
}

fn local_path_value(uri: &str) -> Option<PathBuf> {
    let uri = uri.trim();
    if uri.is_empty() || uri.contains('\0') {
        return None;
    }
    if uri
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:"))
    {
        let url = url::Url::parse(uri).ok()?;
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
    let checked = tokio::task::spawn_blocking(move || artifact_local_path(&artifact)).await;
    let path = match checked {
        Ok(Some(path)) => path,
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
    if let Some(path) = artifact_local_path(artifact) {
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

fn read_artifact_file(artifact: &ArtifactItem) -> Response {
    use std::io::Read as _;
    const LIMIT: u64 = 10 * 1024 * 1024;
    let Some(path) = artifact_local_path(artifact) else {
        return (StatusCode::NOT_FOUND, "No local artifact file").into_response();
    };
    let read = (|| -> std::io::Result<_> {
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
        }
        let file = options.open(&path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            return Err(std::io::Error::other("Artifact must be a regular file"));
        }
        if metadata.len() > LIMIT {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        file.take(LIMIT + 1).read_to_end(&mut bytes)?;
        Ok((bytes.len() as u64 <= LIMIT).then_some(bytes))
    })();
    let bytes = match read {
        Ok(Some(bytes)) => bytes,
        Ok(None) => {
            return (StatusCode::PAYLOAD_TOO_LARGE, "Artifact exceeds 10 MiB").into_response()
        }
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                "Artifact is not a readable regular file",
            )
                .into_response()
        }
    };
    let mime = match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        _ => "text/plain",
    };
    let mut response = (
        [
            (header::CONTENT_TYPE, mime),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        bytes,
    )
        .into_response();
    if mime == "image/svg+xml" {
        response.headers_mut().insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("sandbox"),
        );
    }
    response
}

async fn artifact_file(State(state): State<Arc<AppState>>, uri: Uri) -> Response {
    // Preserve the typed extractor's rejection of ambiguous artifact selectors.
    let mut q = HashMap::new();
    for pair in uri.query().unwrap_or_default().split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let key = percent_decode_query(key);
        if matches!(key.as_str(), "task_id" | "artifact_id")
            && q.insert(key, percent_decode_query(value)).is_some()
        {
            return (StatusCode::BAD_REQUEST, "Duplicate artifact selector").into_response();
        }
    }
    let (Some(task_id), Some(artifact_id)) = (q.get("task_id"), q.get("artifact_id")) else {
        return (StatusCode::BAD_REQUEST, "Missing task_id or artifact_id").into_response();
    };
    let Some(task) = state.tasks.get(task_id) else {
        return (StatusCode::NOT_FOUND, "Task not found").into_response();
    };
    // Never allow a peer/cloud task to nominate a path on this machine.
    if task.node_id != state.node.node_id {
        return (
            StatusCode::BAD_REQUEST,
            "Artifact is not local to this daemon",
        )
            .into_response();
    }
    let artifact = task
        .artifacts
        .iter()
        .find(|a| a.id == *artifact_id)
        .cloned();
    drop(task);
    let Some(artifact) = artifact else {
        return (StatusCode::NOT_FOUND, "Artifact not found in task").into_response();
    };
    tokio::task::spawn_blocking(move || read_artifact_file(&artifact))
        .await
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn artifact_content(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    let Some(artifact) = find_artifact(&state, &id) else {
        return Json(json!({"ok": false, "error": "Artifact not found"})).into_response();
    };
    blocking_json(move || Ok(read_artifact_content(&artifact))).await
}

fn ensure_decision_meta(task: &mut TaskItem) {
    if !task.payload.is_object() {
        task.payload = json!({});
    }
    if !task.payload.get("_meta").is_some_and(Value::is_object) {
        task.payload["_meta"] = json!({});
    }
}

fn decision_result(result: ActionResult, focused: bool, cleared: bool) -> Value {
    let mut value = serde_json::to_value(result).expect("ActionResult serializes");
    value["focused"] = json!(focused);
    value["cleared"] = json!(cleared);
    value
}

// Daemon-only extension: shared core/CLI contracts remain untouched in this stage.
#[derive(Deserialize)]
struct ResolveDecisionRequest {
    option_id: String,
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    updated_input: Option<Value>,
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
            Json(decision_result(
                ActionResult {
                    ok: false,
                    task_id: id,
                    action_id: format!("decision:{}", req.option_id),
                    message: "Decision not found".into(),
                },
                false,
                false,
            )),
        );
    };
    let decision_id = task.decision.as_ref().unwrap().id.clone();
    let pending = state.approvals.info(&decision_id);
    let native_option_kind = pending
        .as_ref()
        .filter(|p| p.kind == ApprovalKind::Acp)
        .filter(|_| {
            !matches!(
                req.option_id.as_str(),
                "approve" | "allow" | "deny" | "reject"
            )
        })
        .and_then(|_| task.payload["acp_permission_options"].as_array())
        .and_then(|options| {
            options
                .iter()
                .find(|o| o["optionId"].as_str() == Some(&req.option_id))
        })
        .and_then(|option| option["kind"].as_str());
    let native_allow = pending.as_ref().is_some_and(|p| {
        (matches!(req.option_id.as_str(), "approve" | "allow")
            && (p.kind != ApprovalKind::Acp
                || task.payload["acp_permission_options"]
                    .as_array()
                    .is_some_and(|options| options.iter().any(|o| o["kind"] == "allow_once"))))
            || matches!(native_option_kind, Some("allow_once" | "allow_always"))
    });
    let native_deny = pending.is_some()
        && (matches!(req.option_id.as_str(), "deny" | "reject")
            || matches!(native_option_kind, Some("reject_once" | "reject_always")));
    let option = task
        .decision
        .as_ref()
        .and_then(|d| d.options.iter().find(|o| o.id == req.option_id));
    let dismissing = matches!(req.option_id.as_str(), "reject" | "dismiss" | "cancel");
    let guardrail_pause = req.option_id == "pause"
        && task
            .decision
            .as_ref()
            .is_some_and(|d| d.id.starts_with("guardrail:"));
    let focus_only = guardrail_pause
        || matches!(
            req.option_id.as_str(),
            "focus" | "open_terminal" | "focus_window" | "jump_to_terminal"
        )
        || task.actions.iter().any(|action| {
            action.id == req.option_id
                && matches!(
                    action.kind.as_str(),
                    "focus" | "open_terminal" | "focus_window"
                )
        });
    if option.is_none() && !dismissing && !focus_only && !native_allow && !native_deny {
        return (
            StatusCode::BAD_REQUEST,
            Json(decision_result(
                ActionResult {
                    ok: false,
                    task_id: task.id,
                    action_id: format!("decision:{}", req.option_id),
                    message: "Unknown decision option".into(),
                },
                false,
                false,
            )),
        );
    }
    let action_id = format!("decision:{}", req.option_id);
    if focus_only {
        let (focused, message) = crate::focus::focus_task(&task).await;
        let decision_id = task.decision.as_ref().map(|d| d.id.clone());
        // Focus is navigation, not native approval. Even failed navigation preserves the blocker.
        let current = state.mutate_task(&task.id, |current| {
            let mut current = current?;
            if current.decision.as_ref().map(|d| &d.id) != decision_id.as_ref() {
                return None;
            }
            ensure_decision_meta(&mut current);
            current.payload["_meta"]["decision_focused_at"] = json!(now_ms());
            current.payload["_meta"]["focused_at"] =
                current.payload["_meta"]["decision_focused_at"].clone();
            current.updated_at = now_ms();
            Some(current)
        });
        let result = ActionResult {
            ok: focused && current.is_some(),
            task_id: task.id,
            action_id,
            message: if current.is_some() {
                message
            } else {
                "Decision is no longer available".into()
            },
        };
        state.broadcast(WsServerFrame::ActionResult {
            result: result.clone(),
        });
        return (
            StatusCode::OK,
            Json(decision_result(result, focused, false)),
        );
    }
    let task_id = task.id.clone();
    if pending.is_some()
        || task
            .payload
            .pointer("/_meta/bidirectional_approval")
            .and_then(Value::as_bool)
            == Some(true)
    {
        let (verdict, resolution, status) = if native_deny && native_option_kind.is_none() {
            (
                Some(ApprovalVerdict::Deny {
                    message: req.note.clone(),
                }),
                "denied",
                Some(TaskStatus::Idle),
            )
        } else if req.option_id == "dismiss" {
            (
                Some(ApprovalVerdict::FallbackTerminal),
                "fallback_terminal",
                None,
            )
        } else if native_allow || native_deny {
            let acp_opt = pending
                .as_ref()
                .filter(|p| p.kind == ApprovalKind::Acp)
                .filter(|_| !matches!(req.option_id.as_str(), "approve" | "allow"))
                .map(|_| req.option_id.clone());
            (
                Some(ApprovalVerdict::Allow {
                    updated_input: req.updated_input,
                    option_id: acp_opt,
                }),
                if native_deny { "denied" } else { "approved" },
                Some(if native_deny {
                    TaskStatus::Idle
                } else {
                    TaskStatus::Running
                }),
            )
        } else {
            (None, "", None)
        };
        let resolved = state.mutate_task(&task_id, |current| {
            let mut current = current?;
            if current.decision.as_ref()?.id != decision_id {
                return None;
            }
            // Removing the registry entry and committing the outcome share the task mutation gate.
            state.approvals.resolve(&decision_id, verdict?)?;
            ensure_decision_meta(&mut current);
            current.decision = None;
            if let Some(status) = status {
                current.status = status;
                current.severity = status.default_severity();
                current.badge = status.as_str().into();
            }
            current.payload["_meta"]["decision_resolution"] = json!(resolution);
            current.payload["_meta"]["decision_resolved_at"] = json!(now_ms());
            current.payload["_meta"]["bidirectional_approval"] = json!(false);
            current.updated_at = now_ms();
            Some(current)
        });
        let ok = resolved.is_some();
        let result = ActionResult {
            ok,
            task_id,
            action_id,
            message: if ok {
                format!("Native permission {resolution}")
            } else {
                "Approval expired, disconnected, or option is unsupported".into()
            },
        };
        state.broadcast(WsServerFrame::ActionResult {
            result: result.clone(),
        });
        return (
            if ok {
                StatusCode::OK
            } else {
                StatusCode::CONFLICT
            },
            Json(decision_result(result, false, ok)),
        );
    }
    if matches!(req.option_id.as_str(), "stop_process" | "distill_handoff") {
        let mut capsule_id = None;
        let mut summary = String::new();
        let mut result = if req.option_id == "stop_process" {
            actions::stop_task_process(&state, &task).await
        } else {
            match state
                .context
                .distill_task(
                    &state,
                    DistillContextRequest {
                        task_id: task_id.clone(),
                        ..Default::default()
                    },
                )
                .await
            {
                Ok(capsule) => {
                    summary = capsule.goal;
                    capsule_id = Some(capsule.id);
                    ActionResult {
                        ok: true,
                        task_id: task_id.clone(),
                        action_id: action_id.clone(),
                        message: "Distilled context for handoff".into(),
                    }
                }
                Err(error) => ActionResult {
                    ok: false,
                    task_id: task_id.clone(),
                    action_id: action_id.clone(),
                    message: error.to_string(),
                },
            }
        };
        result.action_id = action_id;
        let cleared = result.ok
            && (req.option_id == "stop_process" || decision_id.starts_with("guardrail:"))
            && state
                .mutate_task(&task_id, |current| {
                    let mut current = current?;
                    if current.decision.as_ref()?.id != decision_id {
                        return None;
                    }
                    ensure_decision_meta(&mut current);
                    current.decision = None;
                    current.status = if req.option_id == "stop_process" {
                        TaskStatus::Idle
                    } else {
                        TaskStatus::Running
                    };
                    current.severity = current.status.default_severity();
                    current.badge = current.status.as_str().into();
                    current.payload["_meta"]["decision_resolution"] =
                        json!(if req.option_id == "stop_process" {
                            "stopped"
                        } else {
                            "distilled"
                        });
                    current.payload["_meta"]["decision_resolved_at"] = json!(now_ms());
                    current.updated_at = now_ms();
                    Some(current)
                })
                .is_some();
        let code = if result.ok {
            StatusCode::OK
        } else {
            StatusCode::BAD_REQUEST
        };
        state.broadcast(WsServerFrame::ActionResult {
            result: result.clone(),
        });
        let mut value = decision_result(result, false, cleared);
        if let Some(id) = capsule_id {
            value["capsule_id"] = json!(id);
            value["summary"] = json!(summary);
        }
        return (code, Json(value));
    }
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
        let resolution = format!(
            "{} — {}{}",
            decision.question,
            req.option_id,
            req.note
                .as_deref()
                .map(|n| format!(" ({})", n.chars().take(512).collect::<String>()))
                .unwrap_or_default()
        );
        ensure_decision_meta(&mut task);
        task.payload["_meta"]["decision_resolution"] = if req.option_id == "dismiss" {
            json!("dismissed")
        } else {
            json!(resolution)
        };
        task.payload["_meta"]["decision_resolved_at"] = json!(now_ms());
        task.decision = None;
        task.updated_at = now_ms();
        Some(task)
    });
    let Some(resolved) = resolved else {
        return (
            StatusCode::NOT_FOUND,
            Json(decision_result(
                ActionResult {
                    ok: false,
                    task_id,
                    action_id,
                    message: "Decision is no longer available".into(),
                },
                false,
                false,
            )),
        );
    };
    let source_id = resolved.source_id;
    let forwarded = state
        .plugins
        .send_action(&source_id, &task_id, &action_id)
        .await;
    let mut message = if req.option_id == "dismiss" {
        "Dismissed decision alert".into()
    } else {
        format!("Resolved decision with `{}`", req.option_id)
    };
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
    (StatusCode::OK, Json(decision_result(result, false, true)))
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

/// Shared JSON transport keeps the rare Wave 2 POST routes on one Axum handler instantiation.
async fn wave2_post(
    State(state): State<Arc<AppState>>,
    uri: Uri,
    Json(body): Json<Value>,
) -> Response {
    match uri.path() {
        "/v1/hooks/acp" => blocking_json(move || state.acp.handle_hook_event(&state, body)).await,
        "/v1/acp/connect" => {
            let req = match serde_json::from_value(body) {
                Ok(req) => req,
                Err(error) => return invalid_json_err(error).into_response(),
            };
            operation_json(state.acp.connect(&state, &state.approvals, req).await)
        }
        "/v1/receipts" => {
            let req: CreateReceiptRequest = match serde_json::from_value(body) {
                Ok(req) => req,
                Err(error) => return invalid_json_err(error).into_response(),
            };
            operation_json(state.context.create_receipt(&state, req).await)
        }
        _ => permission_hook(state, uri, body).await,
    }
}

async fn acp_sessions(State(state): State<Arc<AppState>>) -> Response {
    Json(state.acp.list_sessions()).into_response()
}

/// Dropping an HTTP request releases both its registry slot and its visible native blocker.
struct PermissionHookGuard {
    state: Arc<AppState>,
    task_id: String,
    decision_id: String,
    _approval: approvals::ApprovalGuard,
}

impl Drop for PermissionHookGuard {
    fn drop(&mut self) {
        self.state
            .approvals
            .resolve(&self.decision_id, ApprovalVerdict::FallbackTerminal);
        self.state.mutate_task(&self.task_id, |task| {
            let mut task = task?;
            if !task
                .decision
                .as_ref()
                .is_some_and(|d| d.id == self.decision_id)
            {
                return None;
            }
            ensure_decision_meta(&mut task);
            task.decision = None;
            task.payload["_meta"]["bidirectional_approval"] = json!(false);
            task.payload["_meta"]["decision_resolution"] = json!("fallback_terminal");
            task.payload["_meta"]["decision_resolved_at"] = json!(now_ms());
            task.payload["_meta"]
                .as_object_mut()
                .unwrap()
                .remove("approval_expires_at");
            task.updated_at = now_ms();
            Some(task)
        });
    }
}

async fn permission_hook(state: Arc<AppState>, uri: Uri, mut body: Value) -> Response {
    if !body.is_object() {
        return (StatusCode::BAD_REQUEST, "Expected hook object").into_response();
    }
    let timeout_secs = parse_query(&uri)
        .get("timeout_secs")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(110)
        .clamp(1, 115) as u64;
    let timeout = Duration::from_secs(timeout_secs);
    let session_id = body
        .get("session_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()[..8].into());
    body["session_id"] = json!(session_id);
    let decision_id = format!(
        "perm:{session_id}:{}",
        &uuid::Uuid::new_v4().to_string()[..8]
    );
    let task_id = format!("claude-code:{session_id}");
    let expires_at = now_ms() + timeout_secs as i64 * 1000;
    let Ok((rx, approval)) =
        state
            .approvals
            .register(decision_id.clone(), task_id.clone(), timeout)
    else {
        return Json(json!({})).into_response();
    };
    let guard = PermissionHookGuard {
        state: state.clone(),
        task_id: task_id.clone(),
        decision_id: decision_id.clone(),
        _approval: approval,
    };
    collectors::claude_code::upsert_permission_request(&state, &body, &decision_id, expires_at);
    if !state
        .tasks
        .get(&task_id)
        .is_some_and(|t| t.decision.as_ref().is_some_and(|d| d.id == decision_id))
    {
        return Json(json!({})).into_response();
    }
    let verdict = approvals::await_verdict(rx, timeout, state.shutdown_token.clone()).await;
    let output = match verdict {
        ApprovalVerdict::Allow { updated_input, .. } => {
            let mut decision = json!({"behavior": "allow"});
            if let Some(input) = updated_input {
                decision["updatedInput"] = input;
            }
            json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": decision}})
        }
        ApprovalVerdict::Deny { message } => {
            let message = message
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "Denied by user in Lian".into());
            json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": {"behavior": "deny", "message": message}}})
        }
        ApprovalVerdict::FallbackTerminal => json!({}),
    };
    drop(guard);
    Json(output).into_response()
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

fn blocking_json<T, F>(operation: F) -> impl std::future::Future<Output = Response>
where
    T: serde::Serialize,
    F: FnOnce() -> anyhow::Result<T> + Send + 'static,
{
    // One blocking task/future implementation for the rare filesystem RPCs.
    blocking_value_json(Box::new(move || Ok(serde_json::to_value(operation()?)?)))
}

async fn blocking_value_json(
    operation: Box<dyn FnOnce() -> anyhow::Result<Value> + Send>,
) -> Response {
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
async fn list_explore(State(state): State<Arc<AppState>>, uri: Uri) -> impl IntoResponse {
    let query = parse_query(&uri);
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
async fn list_capsules(State(state): State<Arc<AppState>>, uri: Uri) -> Response {
    let query = parse_query(&uri);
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
async fn read_context_memory(State(state): State<Arc<AppState>>, uri: Uri) -> Response {
    let query = parse_query(&uri);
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
async fn list_context_claims(State(state): State<Arc<AppState>>, uri: Uri) -> Response {
    let query = parse_query(&uri);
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
    state.request_shutdown();
    (
        StatusCode::OK,
        Json(json!({ "ok": true, "shutting_down": true })),
    )
}

fn serde_url_bootstrap(uri: &Uri) -> Option<String> {
    let url = url::Url::parse(&format!("http://localhost{uri}")).ok()?;
    let mut tokens = url.query_pairs().filter(|(key, _)| key == "bootstrap");
    let (_, token) = tokens.next()?;
    if tokens.next().is_some() {
        return Some(String::new());
    }
    Some(token.into_owned())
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

    if method == Method::GET && req_path == "/" {
        let query = serde_url_bootstrap(&uri);
        if let Some(token) = query {
            if !is_valid_daemon_host(&headers, &state)
                || !state
                    .web_bootstrap
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .consume(&token)
            {
                return unauthorized_response();
            }
            let mut response = (
                StatusCode::FOUND,
                [
                    (header::LOCATION, "/"),
                    (header::CACHE_CONTROL, "no-store"),
                    (header::REFERRER_POLICY, "no-referrer"),
                ],
            )
                .into_response();
            attach_local_session_cookie(&mut response, &state.token);
            return response;
        }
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
        return (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            html,
        )
            .into_response();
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
        Ok(Ok(bytes)) => (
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
            .into_response(),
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
    fn bootstrap_tokens_expire_are_single_use_and_bounded() {
        let mut pending = WebBootstrapTokens::default();
        let (first, expiry) = pending.issue();
        assert!((59_000..=60_000).contains(&expiry.saturating_sub(now_ms())));
        assert!(!pending.consume(&"0".repeat(64)));
        assert!(pending.consume(&first));
        assert!(!pending.consume(&first));
        let (expired, _) = pending.issue();
        pending.0[0].1 = std::time::Instant::now() - Duration::from_secs(1);
        assert!(!pending.consume(&expired));
        for _ in 0..40 {
            pending.issue();
        }
        assert_eq!(pending.0.len(), 32);
    }

    #[tokio::test]
    async fn local_web_auth_decision_and_artifact_bridge_smoke() {
        use crate::spaces::tests::{TestState, TEST_ENV};
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let _env = TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut fixture = TestState::new();
        Arc::get_mut(&mut fixture.state).unwrap().listen_port = port;
        let state = &fixture.state;
        let router = build_router(state.clone());
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let base = format!("http://127.0.0.1:{port}");
        let client = crate::http_client::HttpClient::default().follow_safe_redirects(false);
        for path in ["/", "/index.html", "/dashboard"] {
            let response = client.get(format!("{base}{path}")).send().await.unwrap();
            assert!(response.headers().get(header::SET_COOKIE).is_none());
        }
        assert_eq!(
            client
                .post(format!("{base}/v1/web/bootstrap"))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let issued = client
            .post(format!("{base}/v1/web/bootstrap"))
            .bearer_auth(&state.token)
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .unwrap();
        let exchange = format!(
            "{base}/?bootstrap={}",
            issued["bootstrap_token"].as_str().unwrap()
        );
        assert_eq!(
            client
                .get(&exchange)
                .header(header::HOST, format!("rebound.invalid:{port}"))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let response = client.get(&exchange).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::FOUND);
        assert_eq!(response.headers()[header::LOCATION], "/");
        let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
        assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"));
        let cookie = cookie.split(';').next().unwrap().to_owned();
        assert_eq!(
            client.get(&exchange).send().await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            client
                .get(format!("{base}/v1/tasks"))
                .header(header::COOKIE, &cookie)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            client
                .post(format!("{base}/v1/web/bootstrap"))
                .header(header::COOKIE, &cookie)
                .header(header::ORIGIN, &base)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        for origin in [
            None,
            Some("http://evil.invalid"),
            Some("http://localhost:1"),
        ] {
            let mut request = client
                .post(format!("{base}/api/bootstrap"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(serde_json::to_vec(&json!({"token": state.token})).unwrap());
            if let Some(origin) = origin {
                request = request.header(header::ORIGIN, origin);
            }
            assert_eq!(
                request.send().await.unwrap().status(),
                StatusCode::UNAUTHORIZED
            );
        }
        let response = client
            .post(format!("{base}/api/bootstrap"))
            .header(header::ORIGIN, &base)
            .header(header::CONTENT_TYPE, "application/json")
            .body(serde_json::to_vec(&json!({"token": state.token})).unwrap())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response.headers().contains_key(header::SET_COOKIE));
        assert_eq!(
            client
                .post(format!("{base}/api/bootstrap"))
                .header(header::ORIGIN, &base)
                .header(header::CONTENT_TYPE, "application/json")
                .body(serde_json::to_vec(&json!({"token": "wrong"})).unwrap())
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        for (host, origin) in [
            (format!("rebound.invalid:{port}"), Some(base.clone())),
            (format!("127.0.0.1:{port}"), None),
            (
                format!("127.0.0.1:{port}"),
                Some(format!("http://localhost:{port}")),
            ),
        ] {
            let mut request = format!("ws://127.0.0.1:{port}/v1/ws")
                .into_client_request()
                .unwrap();
            request
                .headers_mut()
                .insert(header::HOST, host.parse().unwrap());
            request
                .headers_mut()
                .insert(header::COOKIE, cookie.parse().unwrap());
            if let Some(origin) = origin {
                request
                    .headers_mut()
                    .insert(header::ORIGIN, origin.parse().unwrap());
            }
            let error = tokio_tungstenite::connect_async(request).await.unwrap_err();
            assert!(
                matches!(error, tokio_tungstenite::tungstenite::Error::Http(response) if response.status() == StatusCode::UNAUTHORIZED)
            );
        }
        let mut ws_request = format!("ws://127.0.0.1:{port}/v1/ws")
            .into_client_request()
            .unwrap();
        ws_request
            .headers_mut()
            .insert(header::COOKIE, cookie.parse().unwrap());
        ws_request
            .headers_mut()
            .insert(header::ORIGIN, base.parse().unwrap());
        let quota = state
            .ws_connections
            .clone()
            .try_acquire_many_owned(64)
            .unwrap();
        assert!(
            matches!(tokio_tungstenite::connect_async(ws_request.clone()).await.unwrap_err(),
            tokio_tungstenite::tungstenite::Error::Http(response) if response.status() == StatusCode::SERVICE_UNAVAILABLE)
        );
        drop(quota);
        let (mut ws, _) = tokio_tungstenite::connect_async(ws_request).await.unwrap();
        assert!(ws.next().await.unwrap().unwrap().is_text());
        use tokio_tungstenite::tungstenite::{error::ProtocolError, Error as WsError};
        let disconnected = |error: &WsError| {
            matches!(
                error,
                WsError::ConnectionClosed
                    | WsError::AlreadyClosed
                    | WsError::Protocol(ProtocolError::ResetWithoutClosingHandshake)
            ) || matches!(
                error,
                WsError::Io(error) if matches!(
                    error.kind(),
                    std::io::ErrorKind::BrokenPipe
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::ConnectionAborted
                        | std::io::ErrorKind::UnexpectedEof
                )
            )
        };
        // The server can reject the frame length before the client finishes writing.
        let sent = ws
            .send(tokio_tungstenite::tungstenite::Message::Text(
                "x".repeat(WS_MESSAGE_LIMIT + 1).into(),
            ))
            .await;
        assert!(sent.is_ok() || matches!(&sent, Err(error) if disconnected(error)));
        let closed = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .unwrap();
        assert!(
            matches!(
                &closed,
                None | Some(Ok(tokio_tungstenite::tungstenite::Message::Close(_)))
            ) || matches!(&closed, Some(Err(error)) if disconnected(error))
        );
        drop(ws);

        let mut task: TaskItem = serde_json::from_value(json!({
            "id": "bridge-task", "node_id": state.node.node_id, "source_id": "smoke", "kind": "custom",
            "title": "Focus smoke", "status": "waiting_input", "severity": "attention", "badge": "waiting",
            "summary": "Needs approval", "updated_at": now_ms(),
            "decision": {"id": "prompt", "question": "Approve?", "created_at": now_ms(),
                "options": [{"id": "focus", "label": "Jump to terminal"}]}
        })).unwrap();
        state.upsert_task(task.clone());
        let resolved = client
            .post(format!("{base}/v1/decisions/prompt/resolve"))
            .bearer_auth(&state.token)
            .header(header::CONTENT_TYPE, "application/json")
            .body(serde_json::to_vec(&json!({"option_id": "focus"})).unwrap())
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .unwrap();
        assert_eq!(resolved["cleared"], false);
        assert!(resolved.get("focused").is_some() && resolved.get("action_id").is_some());
        let current = state.tasks.get(&task.id).unwrap();
        assert_eq!(current.status, TaskStatus::WaitingInput);
        assert_eq!(current.decision, task.decision);
        assert!(current
            .payload
            .pointer("/_meta/decision_focused_at")
            .and_then(Value::as_i64)
            .is_some());
        assert!(current
            .payload
            .pointer("/_meta/decision_resolved_at")
            .is_none());
        drop(current);
        assert!(state.flush_dirty_tasks() > 0);
        let restored = state.db.lock().unwrap().load_tasks().unwrap();
        assert!(restored[0]
            .payload
            .pointer("/_meta/decision_focused_at")
            .is_some());
        let dismissed = client
            .post(format!("{base}/v1/decisions/prompt/resolve"))
            .bearer_auth(&state.token)
            .header(header::CONTENT_TYPE, "application/json")
            .body(serde_json::to_vec(&json!({"option_id": "dismiss"})).unwrap())
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .unwrap();
        assert_eq!(dismissed["cleared"], true);
        assert!(state.tasks.get(&task.id).unwrap().decision.is_none());
        assert_eq!(
            state.tasks.get(&task.id).unwrap().payload["_meta"]["decision_resolution"],
            "dismissed"
        );

        let file = lian_core::data_dir().join("proof.svg");
        std::fs::write(&file, b"<svg xmlns='http://www.w3.org/2000/svg'/>").unwrap();
        let artifact: ArtifactItem = serde_json::from_value(json!({
            "id": "proof", "task_id": task.id, "kind": "file", "title": "Proof", "created_at": now_ms(),
            "uri": "https://example.invalid/not-local", "preview": {"image_path": file}
        })).unwrap();
        assert_eq!(
            artifact_local_path(&artifact).unwrap(),
            file.canonicalize().unwrap()
        );
        task = state.tasks.get(&task.id).unwrap().clone();
        task.artifacts.push(artifact);
        state.upsert_task(task.clone());
        let url = format!(
            "{base}/v1/artifacts/file?task_id={}&artifact_id=proof",
            task.id
        );
        assert_eq!(
            client.get(&url).send().await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        let response = client
            .get(&url)
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "image/svg+xml");
        assert_eq!(
            response.headers()[header::X_CONTENT_TYPE_OPTIONS],
            "nosniff"
        );
        assert_eq!(
            response.headers()[header::CONTENT_SECURITY_POLICY],
            "sandbox"
        );
        assert!(response.text().starts_with("<svg"));
        assert_eq!(
            client
                .get(format!("{url}&task_id=wrong"))
                .bearer_auth(&state.token)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST
        );
        std::fs::OpenOptions::new()
            .write(true)
            .open(&file)
            .unwrap()
            .set_len(10 * 1024 * 1024 + 1)
            .unwrap();
        assert_eq!(
            client
                .get(&url)
                .bearer_auth(&state.token)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
        server.abort();
    }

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
        artifact.uri = Some(url::Url::from_file_path(&path).unwrap().to_string());
        let content = read_artifact_content(&artifact);
        assert_eq!(content["content"].as_str().unwrap().len(), 65_536);
        assert_eq!(content["truncated"], true);
        artifact.uri = Some(path.to_string_lossy().into_owned());
        assert_eq!(
            artifact_local_path(&artifact).unwrap(),
            path.canonicalize().unwrap()
        );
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
    uri: Uri,
) -> Response {
    let raw_query = parse_query(&uri);
    let q_token = raw_query.get("token").cloned();
    let q_space_id = raw_query.get("space_id").cloned();
    let q_tier = raw_query.get("tier").and_then(|v| match v.as_str() {
        "badge" => Some(WsTier::Badge),
        "compact" => Some(WsTier::Compact),
        "detail" => Some(WsTier::Detail),
        _ => None,
    });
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
        if let Some(ref q_token) = q_token {
            if !q_token.is_empty() {
                if constant_time_eq(q_token, &state.token) {
                    pre_authenticated = true;
                } else {
                    return unauthorized_response();
                }
            }
        }
    }

    // Ambient browser credentials require BOTH loopback Host and the same Origin.
    if !pre_authenticated {
        if let Some(cookie_val) = extract_cookie(&headers, LOCAL_SESSION_COOKIE_NAME) {
            if !has_matching_origin(&headers, &state)
                || !constant_time_eq(cookie_val, &local_session_cookie_value(&state.token))
            {
                return unauthorized_response();
            }
            pre_authenticated = true;
        }
    }

    if let Some(id) = &q_space_id {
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
    let initial_tier = q_tier.unwrap_or(WsTier::Detail);

    let Ok(permit) = state.ws_connections.clone().try_acquire_owned() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "WebSocket connection limit reached",
        )
            .into_response();
    };
    // The owned permit covers unauthenticated handshakes too and is released on disconnect/abort.
    ws.max_message_size(WS_MESSAGE_LIMIT)
        .max_frame_size(WS_MESSAGE_LIMIT)
        .on_upgrade(move |socket| async move {
            let _permit = permit;
            handle_ws(socket, state, pre_authenticated, initial_tier, q_space_id).await
        })
        .into_response()
}

async fn send_ws<S>(sender: &mut S, message: Message) -> bool
where
    S: futures_util::Sink<Message> + Unpin,
{
    matches!(
        tokio::time::timeout(WS_WRITE_TIMEOUT, sender.send(message)).await,
        Ok(Ok(()))
    )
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
                    if !send_ws(&mut sender, Message::Pong(data)).await {
                        return;
                    }
                }
                Ok(Some(Ok(Message::Pong(_)))) => continue,
                _ => break,
            }
        }
        if !authed {
            let _ = send_ws(&mut sender, Message::Close(None)).await;
            return;
        }
    }

    if initial_space_id
        .as_ref()
        .is_some_and(|id| state.spaces.get(id).is_none())
    {
        let _ = send_ws(&mut sender, Message::Close(None)).await;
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
                    if !send_ws(&mut sender, Message::Text(bytes)).await {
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
                            if !send_ws(&mut sender, Message::Text(bytes)).await {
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
                            if !send_ws(&mut sender, Message::Text(snap)).await {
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
