use std::collections::VecDeque;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lian_core::{
    now_ms, CliParser, MetricKv, SourceConfig, TaskAction, TaskItem, TaskSeverity, TaskStatus,
};
use serde_json::{json, Value};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};
use tokio::process::Command;

use crate::state::{AppState, CancelToken};

const STREAM_RING_CAPACITY: usize = 20;
const STREAM_COALESCE_MS: u64 = 150;
const MAX_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_LINE_BYTES: usize = 64 * 1024;

/// Keep a bounded prefix, but drain both pipes concurrently so a verbose child cannot block.
async fn drain_bounded(mut reader: impl AsyncRead + Unpin) -> std::io::Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = reader.read(&mut chunk).await?;
        if n == 0 {
            return Ok(output);
        }
        let keep = n.min(MAX_OUTPUT_BYTES.saturating_sub(output.len()));
        output.extend_from_slice(&chunk[..keep]);
    }
}

async fn bounded_output(mut cmd: Command) -> std::io::Result<std::process::Output> {
    let mut child = cmd.spawn()?;
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let (status, stdout, stderr) =
        tokio::try_join!(child.wait(), drain_bounded(stdout), drain_bounded(stderr),)?;
    Ok(std::process::Output {
        status,
        stdout,
        stderr,
    })
}

/// The buffer lives outside the read future: cancelling a select branch loses no partial line.
#[derive(Default)]
struct BoundedLine {
    bytes: Vec<u8>,
    seen: bool,
}

impl BoundedLine {
    async fn next(
        &mut self,
        reader: &mut (impl AsyncBufRead + Unpin),
    ) -> std::io::Result<Option<String>> {
        loop {
            let buf = reader.fill_buf().await?;
            if buf.is_empty() {
                return Ok(self.finish());
            }
            let newline = buf.iter().position(|b| *b == b'\n');
            let take = newline.map_or(buf.len(), |n| n + 1);
            let content = newline.unwrap_or(take);
            let keep = content.min(MAX_LINE_BYTES.saturating_sub(self.bytes.len()));
            self.bytes.extend_from_slice(&buf[..keep]);
            self.seen = true;
            reader.consume(take);
            if newline.is_some() {
                return Ok(self.finish());
            }
        }
    }

    fn finish(&mut self) -> Option<String> {
        if !self.seen {
            return None;
        }
        self.seen = false;
        if self.bytes.last() == Some(&b'\r') {
            self.bytes.pop();
        }
        // Truncation may split a UTF-8 code point; keep a valid bounded prefix.
        let valid = std::str::from_utf8(&self.bytes)
            .map(|_| self.bytes.len())
            .unwrap_or_else(|e| e.valid_up_to());
        let line = String::from_utf8_lossy(&self.bytes[..valid]).into_owned();
        self.bytes.clear();
        Some(line)
    }
}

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
    let output = tokio::time::timeout(timeout, bounded_output(cmd)).await;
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
    let mut reader = BufReader::new(stdout);
    let mut line = BoundedLine::default();
    let mut exit_status = None;
    let mut read_error = None;
    let exit_drain = tokio::time::sleep(Duration::from_secs(1));
    tokio::pin!(exit_drain);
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
            status = child.wait(), if exit_status.is_none() => {
                exit_status = Some(status?);
                // Descendants may inherit stdout; don't wait forever after the command exits.
                exit_drain.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(1));
            }
            _ = &mut exit_drain, if exit_status.is_some() => break,
            line_res = line.next(&mut reader) => {
                match line_res {
                    Err(error) => {
                        read_error = Some(error);
                        let _ = child.kill().await;
                        break;
                    }
                    Ok(Some(line)) => {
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
                    Ok(None) => break,
                }
            }
            _ = &mut flush_sleep, if dirty => {
                dirty = false;
                emit_stream_task(&state, source, cmd_parts, &recent);
            }
        }
    }

    let status = match exit_status {
        Some(status) => status,
        None => tokio::select! {
            _ = cancel.cancelled() => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Ok(());
            }
            status = child.wait() => status?,
        },
    };
    emit_stream_task(&state, source, cmd_parts, &recent);
    let task_id = format!("cli:{}", source.id);
    state.mutate_task(&task_id, |task| {
        let mut task = task?;
        task.status = if status.success() && read_error.is_none() {
            TaskStatus::Succeeded
        } else {
            TaskStatus::Failed
        };
        task.severity = task.status.default_severity();
        task.badge = status
            .code()
            .map(|code| format!("exit {code}"))
            .unwrap_or_else(|| "terminated".into());
        task.summary = match read_error {
            Some(error) => format!("Output read failed: {}", truncate(&error.to_string(), 100)),
            None if status.success() => format!(
                "Completed · {}",
                truncate(
                    recent.back().map(String::as_str).unwrap_or("no output"),
                    100
                )
            ),
            None => format!(
                "Command {} · {}",
                task.badge,
                truncate(
                    recent.back().map(String::as_str).unwrap_or("no output"),
                    100
                )
            ),
        };
        task.payload["exit_code"] = json!(status.code());
        task.updated_at = now_ms();
        task.ttl_ms = Some(30 * 60 * 1000);
        Some(task)
    });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn output_and_lines_are_bounded_but_fully_drained() {
        let bytes = vec![b'x'; MAX_OUTPUT_BYTES * 3];
        assert_eq!(
            drain_bounded(&bytes[..]).await.unwrap().len(),
            MAX_OUTPUT_BYTES
        );
        let mut bytes = vec![b'x'; MAX_LINE_BYTES * 3];
        bytes.extend_from_slice(b"\nnext\n");
        let mut reader = BufReader::new(&bytes[..]);
        let mut line = BoundedLine::default();
        assert_eq!(
            line.next(&mut reader).await.unwrap().unwrap().len(),
            MAX_LINE_BYTES
        );
        assert_eq!(
            line.next(&mut reader).await.unwrap().as_deref(),
            Some("next")
        );
        assert!(line.next(&mut reader).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn stream_eof_reaps_child_and_publishes_terminal_status() {
        use crate::spaces::tests::{TestState, TEST_ENV};
        let _env = TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let fixture = TestState::new();
        for code in [0, 7] {
            #[cfg(not(target_os = "windows"))]
            let command = vec![
                "sh".to_string(),
                "-c".into(),
                format!("printf done; exit {code}"),
            ];
            #[cfg(target_os = "windows")]
            let command = vec![
                "cmd".to_string(),
                "/C".into(),
                format!("echo done & exit /b {code}"),
            ];
            let source: SourceConfig = serde_json::from_value(json!({
                "id": format!("eof-{code}"), "name": "EOF smoke", "kind": "cli", "command": command,
            }))
            .unwrap();
            tokio::time::timeout(
                Duration::from_secs(5),
                run_stream(Arc::clone(&fixture.state), &source, CancelToken::new()),
            )
            .await
            .unwrap()
            .unwrap();
            let task = fixture.state.tasks.get(&format!("cli:eof-{code}")).unwrap();
            assert_eq!(
                task.status,
                if code == 0 {
                    TaskStatus::Succeeded
                } else {
                    TaskStatus::Failed
                }
            );
            assert_eq!(task.payload["exit_code"], code);
            assert!(task.ttl_ms.is_some());
        }
    }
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
