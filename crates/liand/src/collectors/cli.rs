use std::collections::VecDeque;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lian_core::{
    now_ms, CliParser, MetricKv, SourceConfig, TaskAction, TaskItem, TaskSeverity, TaskStatus,
};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use crate::state::{AppState, CancelToken};

const STREAM_RING_CAPACITY: usize = 20;
const STREAM_COALESCE_MS: u64 = 150;

pub async fn run_poll_once(state: &AppState, source: &SourceConfig) {
    let cmd_parts = source.effective_command();
    if cmd_parts.is_empty() {
        return;
    }

    let started = Instant::now();
    let mut cmd = Command::new(&cmd_parts[0]);
    if cmd_parts.len() > 1 {
        cmd.args(&cmd_parts[1..]);
    }
    if let Some(ref cwd) = source.cwd {
        cmd.current_dir(cwd);
    }
    cmd.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let timeout = Duration::from_millis(source.timeout_ms.max(500));
    let output = tokio::time::timeout(timeout, cmd.output()).await;
    let duration_ms = started.elapsed().as_millis() as u64;

    let task = match output {
        Ok(Ok(out)) => {
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let code = out.status.code().unwrap_or(-1);

            if out.status.success() {
                build_parsed_task(state, source, &stdout, duration_ms)
            } else {
                let err_line = stderr
                    .lines()
                    .next()
                    .or_else(|| stdout.lines().next())
                    .unwrap_or("Command failed")
                    .to_string();
                let is_not_running = err_line.to_ascii_lowercase().contains("cannot connect")
                    || err_line.to_ascii_lowercase().contains("daemon");
                TaskItem {
                    id: format!("cli:{}", source.id),
                    node_id: state.node.node_id.clone(),
                    source_id: source.id.clone(),
                    parent_id: None,
                    space_id: None,
                    artifacts: vec![],
                    decision: None,
                    telemetry: None,
                    context_capsule_id: None,
                    kind: "cli.snapshot".into(),
                    title: source.name.clone(),
                    status: if is_not_running {
                        TaskStatus::Idle
                    } else {
                        TaskStatus::Failed
                    },
                    severity: if is_not_running {
                        TaskSeverity::Info
                    } else {
                        TaskSeverity::Warning
                    },
                    progress: None,
                    tags: source.tags.clone(),
                    badge: if is_not_running {
                        "offline".into()
                    } else {
                        format!("exit {}", code)
                    },
                    summary: truncate(&err_line, 120),
                    metrics: vec![MetricKv {
                        label: "Exit".into(),
                        value: code.to_string(),
                        unit: None,
                        tone: Some("warn".into()),
                    }],
                    payload: json!({
                        "command": cmd_parts.join(" "),
                        "exit_code": code,
                        "stderr": stderr,
                        "_meta": { "duration_ms": duration_ms },
                    }),
                    raw: Some(truncate(&format!("{stdout}\n{stderr}"), 4096)),
                    actions: cli_actions(),
                    started_at: None,
                    updated_at: now_ms(),
                    ttl_ms: None,
                }
            }
        }
        Ok(Err(e)) => {
            let not_found = e.kind() == std::io::ErrorKind::NotFound;
            TaskItem {
                id: format!("cli:{}", source.id),
                node_id: state.node.node_id.clone(),
                source_id: source.id.clone(),
                parent_id: None,
                space_id: None,
                artifacts: vec![],
                decision: None,
                telemetry: None,
                context_capsule_id: None,
                kind: "cli.snapshot".into(),
                title: source.name.clone(),
                status: if not_found {
                    TaskStatus::Idle
                } else {
                    TaskStatus::Failed
                },
                severity: TaskSeverity::Info,
                progress: None,
                tags: source.tags.clone(),
                badge: if not_found {
                    "not installed".into()
                } else {
                    "exec error".into()
                },
                summary: if not_found {
                    format!("`{}` not found in PATH", cmd_parts[0])
                } else {
                    format!("Failed to execute `{}`: {}", cmd_parts[0], e)
                },
                metrics: vec![],
                payload: json!({
                    "command": cmd_parts.join(" "),
                    "error": e.to_string(),
                    "_meta": { "duration_ms": duration_ms },
                }),
                raw: None,
                actions: vec![],
                started_at: None,
                updated_at: now_ms(),
                ttl_ms: None,
            }
        }
        Err(_) => TaskItem {
            id: format!("cli:{}", source.id),
            node_id: state.node.node_id.clone(),
            source_id: source.id.clone(),
            parent_id: None,
            space_id: None,
            artifacts: vec![],
            decision: None,
            telemetry: None,
            context_capsule_id: None,
            kind: "cli.snapshot".into(),
            title: source.name.clone(),
            status: TaskStatus::Failed,
            severity: TaskSeverity::Warning,
            progress: None,
            tags: source.tags.clone(),
            badge: "timeout".into(),
            summary: format!("Timed out after {}ms", source.timeout_ms),
            metrics: vec![],
            payload: json!({
                "command": cmd_parts.join(" "),
                "timeout_ms": source.timeout_ms,
                "_meta": { "duration_ms": duration_ms },
            }),
            raw: None,
            actions: vec![],
            started_at: None,
            updated_at: now_ms(),
            ttl_ms: None,
        },
    };

    state.upsert_collected_task(task);
}

pub async fn run_stream(
    state: Arc<AppState>,
    source: &SourceConfig,
    mut cancel: CancelToken,
) -> anyhow::Result<()> {
    let cmd_parts = source.effective_command();
    if cmd_parts.is_empty() {
        return Ok(());
    }

    let mut cmd = Command::new(&cmd_parts[0]);
    if cmd_parts.len() > 1 {
        cmd.args(&cmd_parts[1..]);
    }
    if let Some(ref cwd) = source.cwd {
        cmd.current_dir(cwd);
    }
    cmd.stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);

    let mut child = cmd.spawn()?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("no stdout"))?;
    let mut reader = BufReader::new(stdout).lines();
    let mut recent: VecDeque<String> = VecDeque::with_capacity(STREAM_RING_CAPACITY);
    let mut dirty = false;
    let flush_sleep = tokio::time::sleep(Duration::from_millis(STREAM_COALESCE_MS));
    tokio::pin!(flush_sleep);

    loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Ok(());
            }
            line_res = reader.next_line() => {
                match line_res? {
                    Some(line) => {
                        if recent.len() >= STREAM_RING_CAPACITY {
                            recent.pop_front();
                        }
                        recent.push_back(line);
                        if !dirty {
                            dirty = true;
                            flush_sleep.as_mut().reset(
                                tokio::time::Instant::now() + Duration::from_millis(STREAM_COALESCE_MS)
                            );
                        }
                    }
                    None => {
                        if dirty {
                            emit_stream_task(&state, source, cmd_parts, &recent);
                        }
                        break;
                    }
                }
            }
            _ = &mut flush_sleep, if dirty => {
                dirty = false;
                emit_stream_task(&state, source, cmd_parts, &recent);
            }
        }
    }

    tokio::select! {
        _ = cancel.cancelled() => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Ok(());
        }
        _ = child.wait() => {}
    }
    Ok(())
}

fn emit_stream_task(
    state: &AppState,
    source: &SourceConfig,
    cmd_parts: &[String],
    recent: &VecDeque<String>,
) {
    let latest = recent.back().map(String::as_str).unwrap_or("");
    let lines: Vec<&str> = recent.iter().map(String::as_str).collect();
    let task = TaskItem {
        id: format!("cli:{}", source.id),
        node_id: state.node.node_id.clone(),
        source_id: source.id.clone(),
        parent_id: None,
        space_id: None,
        artifacts: vec![],
        decision: None,
        telemetry: None,
        context_capsule_id: None,
        kind: "cli.stream".into(),
        title: source.name.clone(),
        status: TaskStatus::Running,
        severity: TaskSeverity::Info,
        progress: None,
        tags: source.tags.clone(),
        badge: "streaming".into(),
        summary: truncate(latest, 120),
        metrics: vec![MetricKv {
            label: "Buffered".into(),
            value: recent.len().to_string(),
            unit: Some("lines".into()),
            tone: Some("ok".into()),
        }],
        payload: json!({
            "command": cmd_parts.join(" "),
            "latest": latest,
            "lines": lines,
        }),
        raw: Some(lines.join("\n")),
        actions: vec![],
        started_at: None,
        updated_at: now_ms(),
        ttl_ms: None,
    };
    state.upsert_collected_task(task);
}

fn build_parsed_task(
    state: &AppState,
    source: &SourceConfig,
    stdout: &str,
    duration_ms: u64,
) -> TaskItem {
    let parser = match source.parser {
        CliParser::Auto => {
            if stdout.starts_with('{') || stdout.starts_with('[') {
                CliParser::Json
            } else {
                CliParser::Lines
            }
        }
        other => other,
    };

    match parser {
        CliParser::DockerInfo => {
            if let Ok(v) = serde_json::from_str::<Value>(stdout) {
                return build_docker_info_task(state, source, v, stdout, duration_ms);
            }
        }
        CliParser::Json => {
            if let Ok(v) = serde_json::from_str::<Value>(stdout) {
                return build_json_task(state, source, v, stdout, duration_ms);
            }
        }
        _ => {}
    }

    let lines: Vec<&str> = stdout.lines().filter(|l| !l.trim().is_empty()).collect();
    let first = lines.first().copied().unwrap_or("(empty output)");

    TaskItem {
        id: format!("cli:{}", source.id),
        node_id: state.node.node_id.clone(),
        source_id: source.id.clone(),
        parent_id: None,
        space_id: None,
        artifacts: vec![],
        decision: None,
        telemetry: None,
        context_capsule_id: None,
        kind: "cli.snapshot".into(),
        title: source.name.clone(),
        status: TaskStatus::Succeeded,
        severity: TaskSeverity::Info,
        progress: None,
        tags: source.tags.clone(),
        badge: format!("{} lines", lines.len()),
        summary: truncate(first, 120),
        metrics: vec![MetricKv {
            label: "Lines".into(),
            value: lines.len().to_string(),
            unit: None,
            tone: Some("ok".into()),
        }],
        payload: json!({
            "command": source.effective_command().join(" "),
            "lines": lines.into_iter().take(40).collect::<Vec<_>>(),
            "_meta": { "duration_ms": duration_ms },
        }),
        raw: Some(truncate(stdout, 4096)),
        actions: cli_actions(),
        started_at: None,
        updated_at: now_ms(),
        ttl_ms: None,
    }
}

fn build_docker_info_task(
    state: &AppState,
    source: &SourceConfig,
    v: Value,
    stdout: &str,
    duration_ms: u64,
) -> TaskItem {
    let running = v
        .get("ContainersRunning")
        .and_then(|x| x.as_i64())
        .unwrap_or(0);
    let stopped = v
        .get("ContainersStopped")
        .and_then(|x| x.as_i64())
        .unwrap_or(0);
    let paused = v
        .get("ContainersPaused")
        .and_then(|x| x.as_i64())
        .unwrap_or(0);
    let images = v.get("Images").and_then(|x| x.as_i64()).unwrap_or(0);
    let ncpu = v.get("NCPU").and_then(|x| x.as_i64()).unwrap_or(0);
    let mem_gb =
        v.get("MemTotal").and_then(|x| x.as_f64()).unwrap_or(0.0) / (1024.0 * 1024.0 * 1024.0);
    let version = v
        .get("ServerVersion")
        .and_then(|x| x.as_str())
        .unwrap_or("unknown");

    TaskItem {
        id: format!("cli:{}", source.id),
        node_id: state.node.node_id.clone(),
        source_id: source.id.clone(),
        parent_id: None,
        space_id: None,
        artifacts: vec![],
        decision: None,
        telemetry: None,
        context_capsule_id: None,
        kind: "cli.snapshot".into(),
        title: source.name.clone(),
        status: if running > 0 {
            TaskStatus::Running
        } else {
            TaskStatus::Idle
        },
        severity: TaskSeverity::Info,
        progress: None,
        tags: source.tags.clone(),
        badge: format!("{} up · {} imgs", running, images),
        summary: format!(
            "Engine {} · {} running, {} stopped, {} paused · {} images",
            version, running, stopped, paused, images
        ),
        metrics: vec![
            MetricKv {
                label: "Running".into(),
                value: running.to_string(),
                unit: None,
                tone: Some(if running > 0 { "ok" } else { "neutral" }.into()),
            },
            MetricKv {
                label: "Stopped".into(),
                value: stopped.to_string(),
                unit: None,
                tone: Some("neutral".into()),
            },
            MetricKv {
                label: "Images".into(),
                value: images.to_string(),
                unit: None,
                tone: Some("neutral".into()),
            },
            MetricKv {
                label: "Version".into(),
                value: version.into(),
                unit: None,
                tone: Some("neutral".into()),
            },
            MetricKv {
                label: "CPUs".into(),
                value: ncpu.to_string(),
                unit: None,
                tone: Some("neutral".into()),
            },
            MetricKv {
                label: "Memory".into(),
                value: format!("{:.1}", mem_gb),
                unit: Some("GB".into()),
                tone: Some("neutral".into()),
            },
        ],
        payload: json!({
            "server_version": version,
            "containers_running": running,
            "containers_stopped": stopped,
            "containers_paused": paused,
            "images": images,
            "ncpu": ncpu,
            "mem_gb": (mem_gb * 10.0).round() / 10.0,
            "_meta": { "duration_ms": duration_ms },
        }),
        raw: Some(truncate(stdout, 4096)),
        actions: cli_actions(),
        started_at: None,
        updated_at: now_ms(),
        ttl_ms: None,
    }
}

fn build_json_task(
    state: &AppState,
    source: &SourceConfig,
    v: Value,
    stdout: &str,
    duration_ms: u64,
) -> TaskItem {
    let mut metrics = Vec::new();
    if let Some(obj) = v.as_object() {
        for (k, val) in obj.iter().take(6) {
            let formatted = match val {
                Value::String(s) => truncate(s, 32),
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                Value::Array(a) => format!("{} items", a.len()),
                Value::Object(o) => format!("{} keys", o.len()),
                Value::Null => "null".into(),
            };
            metrics.push(MetricKv {
                label: k.clone(),
                value: formatted,
                unit: None,
                tone: Some("neutral".into()),
            });
        }
    }

    let summary = metrics
        .iter()
        .take(3)
        .map(|m| format!("{}={}", m.label, m.value))
        .collect::<Vec<_>>()
        .join(" · ");

    let badge = match &v {
        Value::Object(obj) => format!("{} keys", obj.len()),
        Value::Array(arr) => format!("{} items", arr.len()),
        _ => "ok".into(),
    };

    let payload = match v {
        Value::Object(mut map) => {
            map.insert("_meta".into(), json!({ "duration_ms": duration_ms }));
            Value::Object(map)
        }
        other => json!({
            "value": other,
            "_meta": { "duration_ms": duration_ms },
        }),
    };

    TaskItem {
        id: format!("cli:{}", source.id),
        node_id: state.node.node_id.clone(),
        source_id: source.id.clone(),
        parent_id: None,
        space_id: None,
        artifacts: vec![],
        decision: None,
        telemetry: None,
        context_capsule_id: None,
        kind: "cli.snapshot".into(),
        title: source.name.clone(),
        status: TaskStatus::Succeeded,
        severity: TaskSeverity::Info,
        progress: None,
        tags: source.tags.clone(),
        badge,
        summary: if summary.is_empty() {
            "JSON snapshot".into()
        } else {
            summary
        },
        metrics,
        payload,
        raw: Some(truncate(stdout, 4096)),
        actions: cli_actions(),
        started_at: None,
        updated_at: now_ms(),
        ttl_ms: None,
    }
}

fn cli_actions() -> Vec<TaskAction> {
    vec![TaskAction {
        id: "rerun".into(),
        label: "Re-run".into(),
        kind: "rerun".into(),
        danger: false,
    }]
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
