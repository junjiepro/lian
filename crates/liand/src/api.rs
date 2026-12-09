use std::collections::HashMap;
use std::path::{Component, PathBuf};
use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use lian_core::{
    current_target_triple, now_ms, resolve_web_dir, BoardConfig, CloudAuthRequest, CloudStatus,
    EmitTaskRequest, HealthResponse, LianWebConfig, NodeInfo, PairInfo, PeerConfig, PeerPermission,
    PluginInfo, SourceConfig, SourceKind, SystemVersionInfo, TaskItem, TaskStatus, TrustedPeer,
    WebMode, WsClientFrame, WsServerFrame,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tower_http::cors::{Any, CorsLayer};
use tracing::{debug, warn};

use crate::actions;
use crate::collectors;
use crate::mesh;
use crate::state::AppState;

pub fn build_router(state: Arc<AppState>) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    Router::new()
        .route("/v1/health", get(health))
        .route("/v1/tasks", get(list_tasks))
        .route("/v1/tasks/emit", post(emit_task))
        .route("/v1/tasks/{id}", delete(delete_task))
        .route("/v1/tasks/{id}/actions/{action_id}", post(invoke_task_action))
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
        // M3: Multi-machine Mesh
        .route("/v1/nodes", get(list_nodes))
        .route("/v1/nodes/pair-info", get(get_pair_info))
        .route("/v1/nodes/discover", get(discover_nodes))
        .route("/v1/nodes/{node_id}/boards", get(list_node_boards))
        .route("/v1/peers", get(list_peers).post(add_peer))
        .route("/v1/peers/{id}", delete(remove_peer))
        .route("/v1/trusted-peers", get(list_trusted_peers))
        .route("/v1/trusted-peers/{node_id}", patch(update_trusted_peer_permission).delete(revoke_trusted_peer))
        .route("/v1/peer/ws", get(peer_ws_handler))
        // M4: Supabase Cloud Sync
        .route("/v1/cloud/status", get(cloud_status))
        .route("/v1/cloud/login", post(cloud_login))
        .route("/v1/cloud/signup", post(cloud_signup))
        .route("/v1/cloud/logout", post(cloud_logout))
        .route("/v1/cloud/sync", post(cloud_sync))
        // M5 & M6: Dual-Mode Web Config Discovery + System Version / Shutdown
        .route("/api/lian-config.json", get(local_web_config))
        .route("/.well-known/lian-cloud.json", get(local_web_config))
        .route("/v1/system/version", get(system_version))
        .route("/v1/system/shutdown", post(system_shutdown))
        // Client WS
        .route("/v1/ws", get(ws_handler))
        // M5: Local Web static bundle hosting (SPA fallback)
        .fallback(serve_local_web)
        .layer(cors)
        .with_state(state)
}

async fn health(State(state): State<Arc<AppState>>) -> Json<HealthResponse> {
    let tasks = state.snapshot_tasks();
    let waiting_count = tasks
        .iter()
        .filter(|t| t.status == TaskStatus::WaitingInput)
        .count();

    Json(HealthResponse {
        ok: true,
        node: state.node.clone(),
        uptime_ms: now_ms().saturating_sub(state.started_at),
        task_count: tasks.len(),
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
    let severity = req.severity.unwrap_or_else(|| req.status.default_severity());
    let badge = req
        .badge
        .unwrap_or_else(|| req.status.as_str().to_string());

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
    };

    state.upsert_task(task.clone());
    (StatusCode::OK, Json(task))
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
    Json(body): Json<Value>,
) -> impl IntoResponse {
    match provider.as_str() {
        "claude-code" | "claude" => collectors::claude_code::ingest_hook(&state, body),
        "codex" => collectors::codex::ingest_hook(&state, body),
        "orca" => collectors::orca::ingest_hook(&state, body),
        other => {
            warn!("Unknown hook provider: {}", other);
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "ok": false, "error": format!("unknown provider: {other}") })),
            );
        }
    }
    (StatusCode::OK, Json(json!({ "ok": true })))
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
    let is_new_cli = source.kind == SourceKind::Cli && !state.sources.contains_key(&source.id);
    match state.save_source(source.clone()) {
        Ok(()) => {
            if is_new_cli {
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
        Err(e) => (StatusCode::NOT_FOUND, Json(json!({ "error": e.to_string() }))),
    }
}

async fn disable_plugin(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match state.plugins.set_enabled(&state, &id, false) {
        Ok(info) => (StatusCode::OK, Json(json!(info))),
        Err(e) => (StatusCode::NOT_FOUND, Json(json!({ "error": e.to_string() }))),
    }
}

async fn remove_plugin(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match state.plugins.remove_plugin(&state, &id) {
        Ok(true) => (StatusCode::OK, Json(json!({ "deleted": true, "id": id }))),
        Ok(false) => (StatusCode::NOT_FOUND, Json(json!({ "deleted": false, "id": id }))),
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
    (StatusCode::OK, Json(json!({ "deleted": existed, "id": id })))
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
    let removed = state.trusted_peers.remove(&node_id).is_some();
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
    (StatusCode::OK, Json(json!({ "ok": true, "shutting_down": true })))
}

async fn serve_local_web(uri: Uri) -> Response {
    let req_path = uri.path();
    if req_path.starts_with("/v1/") || req_path.starts_with("/api/") {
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

    match tokio::fs::read(&target).await {
        Ok(bytes) => {
            let mime = guess_mime(&target);
            (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, mime),
                    (header::CACHE_CONTROL, if target.ends_with("index.html") { "no-cache" } else { "public, max-age=3600" }),
                ],
                bytes,
            )
                .into_response()
        }
        Err(_) => (StatusCode::NOT_FOUND, "not found").into_response(),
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

async fn ws_handler(ws: WebSocketUpgrade, State(state): State<Arc<AppState>>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_ws(socket, state))
}

async fn handle_ws(socket: WebSocket, state: Arc<AppState>) {
    let (mut sender, mut receiver) = socket.split();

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
    if let Ok(txt) = serde_json::to_string(&snapshot) {
        if sender.send(Message::Text(txt.into())).await.is_err() {
            return;
        }
    }

    let mut rx = state.tx.subscribe();
    let send_task = tokio::spawn(async move {
        while let Ok(frame) = rx.recv().await {
            if let Ok(txt) = serde_json::to_string(&frame) {
                if sender.send(Message::Text(txt.into())).await.is_err() {
                    break;
                }
            }
        }
    });

    while let Some(Ok(msg)) = receiver.next().await {
        match msg {
            Message::Text(txt) => {
                if let Ok(cmd) = serde_json::from_str::<WsClientFrame>(&txt) {
                    match cmd {
                        WsClientFrame::Ping { ts } => {
                            let _ = state.tx.send(WsServerFrame::Pong { ts });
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
                            tokio::spawn(async move {
                                actions::invoke_action(&st, &task_id, &action_id).await;
                            });
                        }
                        WsClientFrame::SaveBoard { board } => {
                            let _ = state.save_board(board);
                        }
                        WsClientFrame::SaveSource { source } => {
                            let is_new_cli = source.kind == SourceKind::Cli
                                && !state.sources.contains_key(&source.id);
                            if state.save_source(source.clone()).is_ok() && is_new_cli {
                                collectors::spawn_cli_source(Arc::clone(&state), source);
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
}
