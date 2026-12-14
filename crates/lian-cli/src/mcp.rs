use super::DaemonRequestExt;
use anyhow::Result;
use lian_core::{
    ActionResult, ArtifactItem, ClaimFilesRequest, ClaimFilesResponse, EmitTaskRequest, NodeInfo,
    PinContextRequest, PublishArtifactRequest, SpaceContextSnapshot, SpaceMemoryNote, TaskItem,
    TaskStatus,
};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// Lightweight MCP (Model Context Protocol) stdio JSON-RPC 2.0 server (`lian mcp`).
/// Exposes Lian tasks, nodes, and actions to Claude Code, Codex, Orca, or any MCP client.
pub async fn run_mcp_server(base_url: &str) -> Result<()> {
    let client = super::api_client(5_000)?;

    let stdin = BufReader::new(tokio::io::stdin());
    let mut lines = stdin.lines();
    let mut stdout = tokio::io::stdout();

    while let Some(line) = lines.next_line().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => continue,
        };

        let id = req.get("id").cloned();
        let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        // Notifications have no id -> no response required
        if id.is_none() && method.starts_with("notifications/") {
            continue;
        }

        let response = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": {} },
                    "serverInfo": {
                        "name": "lian-mcp",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }
            }),
            "ping" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {}
            }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "tools": tool_definitions() }
            }),
            "tools/call" => {
                let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let call_result = dispatch_tool(&client, base_url, name, args).await;
                match call_result {
                    Ok(val) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{
                                "type": "text",
                                "text": serde_json::to_string_pretty(&val).unwrap_or_default()
                            }],
                            "isError": val.get("ok").and_then(Value::as_bool) == Some(false)
                        }
                    }),
                    Err(e) if e.downcast_ref::<InvalidParams>().is_some() => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32602, "message": e.to_string() }
                    }),
                    Err(e) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{
                                "type": "text",
                                "text": format!("Error: {e}")
                            }],
                            "isError": true
                        }
                    }),
                }
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {
                    "code": -32601,
                    "message": format!("Method not found: {method}")
                }
            }),
        };

        let out = serde_json::to_string(&response)?;
        stdout.write_all(out.as_bytes()).await?;
        stdout.write_all(b"\n").await?;
        stdout.flush().await?;
    }

    Ok(())
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "lian_list_tasks",
            "description": "List live tasks and AI agent sessions tracked by Lian across local and mesh nodes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "status": { "type": "string", "description": "Filter by status: running | waiting_input | idle | succeeded | failed" },
                    "source": { "type": "string", "description": "Filter by source_id prefix (e.g. claude-code, orca, codex, sysinfo)" },
                    "board": { "type": "string", "description": "Filter by board ID (e.g. agents, overview, infra)" },
                    "node": { "type": "string", "description": "Filter by node_id, hostname, or 'local'" }
                }
            }
        },
        {
            "name": "lian_waiting_tasks",
            "description": "Return all tasks currently awaiting human input (status = waiting_input).",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "lian_emit_task",
            "description": "Create or update a custom task item in Lian.",
            "inputSchema": {
                "type": "object",
                "required": ["id", "title"],
                "properties": {
                    "id": { "type": "string" },
                    "source_id": { "type": "string" },
                    "title": { "type": "string" },
                    "status": { "type": "string", "description": "running | waiting_input | idle | succeeded | failed" },
                    "summary": { "type": "string" },
                    "badge": { "type": "string" }
                }
            }
        },
        {
            "name": "lian_list_nodes",
            "description": "List the local node and all connected remote mesh nodes.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "lian_artifact_publish",
            "description": "Publish a structured deliverable to Lian's artifact gallery, optionally linking an LCP capsule.",
            "inputSchema": {
                "type": "object",
                "required": ["task_id", "kind", "title"],
                "properties": {
                    "task_id": { "type": "string", "minLength": 1 },
                    "kind": { "type": "string", "enum": ["preview_url", "screenshot", "diff_summary", "report_md", "pull_request", "file", "metric_snapshot"] },
                    "title": { "type": "string", "minLength": 1 },
                    "summary": { "type": "string" },
                    "space_id": { "type": "string", "description": "Space ID; omission inherits task_id's Space if that task exists." },
                    "uri": { "type": "string", "description": "Preview URL or artifact file path." },
                    "preview": { "description": "Structured JSON preview, such as diff statistics or a Markdown excerpt." },
                    "context_capsule_id": { "type": "string" }
                }
            }
        },
        {
            "name": "lian_context_read",
            "description": "Read a Space's shared brain: pinned facts and decisions, recent LCP capsules, and active advisory file claims. Provide space_id to select a Space; omission reads the default Space, not a UI selection.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "space_id": { "type": "string", "description": "Space ID; omit to read the default Space." }
                }
            }
        },
        {
            "name": "lian_context_pin",
            "description": "Pin a verified fact or decision to Space memory for other agents to reuse. Uses explicit space_id, otherwise infers the Space from task_id, otherwise uses the default Space; does not follow a UI selection.",
            "inputSchema": {
                "type": "object",
                "required": ["kind", "content"],
                "properties": {
                    "space_id": { "type": "string", "description": "Space ID; omission infers it from task_id, falling back to default." },
                    "kind": { "type": "string", "enum": ["fact", "decision"] },
                    "content": { "type": "string", "minLength": 1 },
                    "source_agent": { "type": "string" },
                    "task_id": { "type": "string" }
                }
            }
        },
        {
            "name": "lian_files_claim",
            "description": "Claim an advisory file-edit lease and return the claim plus overlapping conflicts from other parallel agents. This does not lock files. Uses explicit space_id, otherwise infers the Space from task_id, otherwise uses the default Space; does not follow a UI selection.",
            "inputSchema": {
                "type": "object",
                "required": ["agent", "files"],
                "properties": {
                    "agent": { "type": "string", "minLength": 1 },
                    "files": { "type": "array", "minItems": 1, "items": { "type": "string", "minLength": 1 } },
                    "space_id": { "type": "string", "description": "Space ID; omission infers it from task_id, falling back to default." },
                    "task_id": { "type": "string" },
                    "note": { "type": "string" },
                    "ttl_secs": { "type": "integer", "minimum": 1, "description": "Requested lease lifetime in seconds." }
                }
            }
        },
        {
            "name": "lian_invoke_action",
            "description": "Invoke a task action (e.g. rerun, mute, dismiss, focus, or L2 plugin custom action).",
            "inputSchema": {
                "type": "object",
                "required": ["task_id", "action_id"],
                "properties": {
                    "task_id": { "type": "string" },
                    "action_id": { "type": "string" }
                }
            }
        }
    ])
}

#[derive(Debug)]
struct InvalidParams(String);

impl std::fmt::Display for InvalidParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for InvalidParams {}

/// Encode exactly one path segment, never a path, query, or pre-encoded input.
fn path_segment(args: &Value, name: &str) -> Result<String> {
    let segment = args
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| InvalidParams(format!("`{name}` must be a non-empty path segment")))?;
    if segment.is_empty()
        || matches!(segment, "." | "..")
        || segment.chars().any(|c| {
            c.is_control() || c.is_whitespace() || matches!(c, '/' | '\\' | '?' | '#' | '%')
        })
    {
        return Err(InvalidParams(format!("`{name}` contains an invalid path segment")).into());
    }
    let mut encoded = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else {
            use std::fmt::Write;
            write!(&mut encoded, "%{byte:02X}")?;
        }
    }
    Ok(encoded)
}

async fn dispatch_tool(
    client: &reqwest::Client,
    base_url: &str,
    name: &str,
    args: Value,
) -> Result<Value> {
    match name {
        "lian_list_tasks" => {
            let mut params: Vec<(&str, String)> = Vec::new();
            for key in ["status", "source", "board", "node"] {
                if let Some(v) = args.get(key).and_then(|x| x.as_str()) {
                    if !v.is_empty() {
                        params.push((key, v.to_string()));
                    }
                }
            }
            let tasks: Vec<TaskItem> = client
                .get(format!("{base_url}/v1/tasks"))
                .query(&params)
                .send_daemon()
                .await?
                .json()
                .await?;
            Ok(serde_json::to_value(tasks)?)
        }
        "lian_waiting_tasks" => {
            let tasks: Vec<TaskItem> = client
                .get(format!("{base_url}/v1/tasks"))
                .query(&[("status", "waiting_input")])
                .send_daemon()
                .await?
                .json()
                .await?;
            Ok(serde_json::to_value(tasks)?)
        }
        "lian_emit_task" => {
            let id = args
                .get("id")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("missing required argument `id`"))?
                .to_string();
            let title = args
                .get("title")
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow::anyhow!("missing required argument `title`"))?
                .to_string();
            let source_id = args
                .get("source_id")
                .and_then(|v| v.as_str())
                .unwrap_or("mcp")
                .to_string();
            let status = args
                .get("status")
                .and_then(|v| v.as_str())
                .map(TaskStatus::parse)
                .unwrap_or(TaskStatus::Running);
            let summary = args
                .get("summary")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let badge = args.get("badge").and_then(|v| v.as_str()).map(String::from);

            let req = EmitTaskRequest {
                id,
                source_id,
                parent_id: None,
                kind: "mcp".into(),
                title,
                status,
                severity: None,
                progress: None,
                tags: vec!["mcp".into()],
                badge,
                summary,
                metrics: vec![],
                payload: json!({}),
                raw: None,
                actions: vec![],
                ttl_ms: None,
                space_id: None,
                artifacts: vec![],
                decision: None,
                telemetry: None,
                context_capsule_id: None,
            };
            let task: TaskItem = client
                .post(format!("{base_url}/v1/tasks/emit"))
                .json(&req)
                .send_daemon()
                .await?
                .json()
                .await?;
            Ok(serde_json::to_value(task)?)
        }
        "lian_list_nodes" => {
            let nodes: Vec<NodeInfo> = client
                .get(format!("{base_url}/v1/nodes"))
                .send_daemon()
                .await?
                .json()
                .await?;
            Ok(serde_json::to_value(nodes)?)
        }
        "lian_invoke_action" => {
            let task_id = path_segment(&args, "task_id")?;
            let action_id = path_segment(&args, "action_id")?;
            let resp = client
                .post(format!("{base_url}/v1/tasks/{task_id}/actions/{action_id}"))
                .send_daemon_unchecked()
                .await?;
            let res: ActionResult = resp.json().await?;
            Ok(serde_json::to_value(res)?)
        }
        "lian_artifact_publish" => {
            let request: PublishArtifactRequest = serde_json::from_value(args)?;
            anyhow::ensure!(
                !request.task_id.trim().is_empty(),
                "task_id must not be empty"
            );
            anyhow::ensure!(!request.title.trim().is_empty(), "title must not be empty");
            let artifact: ArtifactItem = client
                .post(format!("{base_url}/v1/artifacts"))
                .json(&request)
                .send_daemon()
                .await?
                .json()
                .await?;
            Ok(serde_json::to_value(artifact)?)
        }
        "lian_context_read" => {
            let space_id: Option<String> =
                serde_json::from_value(args.get("space_id").cloned().unwrap_or(Value::Null))?;
            let params: Vec<_> = space_id.into_iter().map(|id| ("space_id", id)).collect();
            let snapshot: SpaceContextSnapshot = client
                .get(format!("{base_url}/v1/context/memory"))
                .query(&params)
                .send_daemon()
                .await?
                .json()
                .await?;
            Ok(serde_json::to_value(snapshot)?)
        }
        "lian_context_pin" => {
            let request: PinContextRequest = serde_json::from_value(args)?;
            anyhow::ensure!(
                matches!(request.kind.as_str(), "fact" | "decision"),
                "kind must be fact or decision"
            );
            anyhow::ensure!(
                !request.content.trim().is_empty(),
                "content must not be empty"
            );
            let note: SpaceMemoryNote = client
                .post(format!("{base_url}/v1/context/pin"))
                .json(&request)
                .send_daemon()
                .await?
                .json()
                .await?;
            Ok(serde_json::to_value(note)?)
        }
        "lian_files_claim" => {
            let request: ClaimFilesRequest = serde_json::from_value(args)?;
            anyhow::ensure!(!request.agent.trim().is_empty(), "agent must not be empty");
            anyhow::ensure!(
                !request.files.is_empty()
                    && request.files.iter().all(|file| !file.trim().is_empty()),
                "files must contain at least one non-empty path"
            );
            anyhow::ensure!(request.ttl_secs != Some(0), "ttl_secs must be positive");
            let claims: ClaimFilesResponse = client
                .post(format!("{base_url}/v1/context/claims"))
                .json(&request)
                .send_daemon()
                .await?
                .json()
                .await?;
            Ok(serde_json::to_value(claims)?)
        }
        other => anyhow::bail!("Unknown MCP tool: {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn path_segments_reject_traversal_before_http_and_encode_ids() {
        let client = reqwest::Client::new();
        for bad in [
            "",
            ".",
            "..",
            "../../../system/shutdown",
            "a/b",
            "a\\b",
            "a?b",
            "a#b",
            "%2f",
            "a\n",
            "a\u{7f}",
            "a b",
            "a\u{a0}b",
        ] {
            for name in ["task_id", "action_id"] {
                let mut args = json!({"task_id": "task", "action_id": "refresh"});
                args[name] = json!(bad);
                // An invalid URL would fail differently if dispatch reached HTTP.
                let error = dispatch_tool(&client, "not a URL", "lian_invoke_action", args)
                    .await
                    .unwrap_err();
                assert!(
                    error.downcast_ref::<InvalidParams>().is_some(),
                    "{name}: {bad:?}"
                );
            }
        }
        assert!(path_segment(&json!({}), "task_id").is_err());
        let encoded = path_segment(&json!({"id": "agent:涟@x&y"}), "id").unwrap();
        assert_eq!(encoded, "agent%3A%E6%B6%9F%40x%26y");
        let url = reqwest::Url::parse(&format!(
            "http://localhost/v1/tasks/{encoded}/actions/refresh"
        ))
        .unwrap();
        assert_eq!(url.path_segments().unwrap().count(), 5);
    }
}
