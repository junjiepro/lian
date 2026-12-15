use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::io::{IsTerminal, Write};
use std::process::{ExitStatus, Stdio};
use std::time::{Duration, SystemTime};

use super::DaemonRequestExt;
use anyhow::{Context, Result};
use lian_core::{
    now_ms, AgentTelemetry, ArtifactItem, ArtifactKind, EmitTaskRequest, TaskStatus, TerminalHint,
};
use serde_json::json;
use tokio::process::Command;
use tokio::time::Instant;

const EMIT_TIMEOUT_MS: u64 = 200;

pub async fn run(
    base_url: &str,
    threshold_secs: Option<u64>,
    title: Option<String>,
    space_id: Option<String>,
    as_json: bool,
    summary_path: Option<std::path::PathBuf>,
    command: Vec<String>,
) -> Result<i32> {
    anyhow::ensure!(!command.is_empty(), "A command is required after `--`");
    // Fail before starting work if automation's summary destination is unusable.
    let mut summary_file = summary_path
        .as_ref()
        .map(|path| {
            std::fs::File::create(path)
                .with_context(|| format!("Cannot create summary file {}", path.display()))
        })
        .transpose()?;
    let threshold_secs = match threshold_secs {
        Some(seconds) => seconds,
        None => std::env::var("LIAN_WRAP_THRESHOLD_SECS")
            .ok()
            .map(|value| value.parse::<u64>())
            .transpose()
            .context("LIAN_WRAP_THRESHOLD_SECS must be an unsigned integer")?
            .unwrap_or(10),
    };
    let threshold = Duration::from_secs(threshold_secs);
    let command_display = command
        .iter()
        .map(|arg| {
            if arg.is_empty()
                || arg.chars().any(char::is_whitespace)
                || arg.contains(['\'', '"', '\\', '$', ';', '|', '&', '<', '>'])
            {
                format!("{arg:?}")
            } else {
                arg.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let title = title.unwrap_or_else(|| command_display.clone());
    let cwd = std::env::current_dir()
        .ok()
        .map(|path| path.to_string_lossy().into_owned());
    // RandomState is independently OS-seeded; retain 48 random bits for a short ID.
    let random = RandomState::new().hash_one((std::process::id(), SystemTime::now()));
    let id = format!("wrap:{:012x}", random & 0xffff_ffff_ffff);
    let mut task = EmitTaskRequest {
        id,
        source_id: "wrap".into(),
        parent_id: None,
        kind: "cli.wrap".into(),
        title,
        status: TaskStatus::Running,
        severity: None,
        progress: None,
        tags: vec!["cli-wrap".into()],
        badge: Some("Running".into()),
        summary: command_display.clone(),
        metrics: vec![],
        payload: json!({ "command": command, "cwd": cwd }),
        raw: None,
        actions: vec![],
        // Heartbeats keep live work present; SIGKILL/crashes must not leave immortal tasks.
        ttl_ms: Some(180_000),
        space_id,
        artifacts: vec![],
        decision: None,
        telemetry: Some(AgentTelemetry {
            cwd: cwd.clone(),
            terminal_hint: Some(TerminalHint {
                pid: Some(std::process::id()),
                app: nonempty_env("TERM_PROGRAM"),
                tmux_pane: nonempty_env("TMUX_PANE"),
                cwd: cwd.clone(),
                tty: terminal_tty(),
                wt_session: nonempty_env("WT_SESSION"),
                iterm_session_id: nonempty_env("ITERM_SESSION_ID"),
                wezterm_pane: nonempty_env("WEZTERM_PANE"),
                kitty_window_id: nonempty_env("KITTY_WINDOW_ID"),
                wsl_distro: nonempty_env("WSL_DISTRO_NAME"),
                ..Default::default()
            }),
            ..Default::default()
        }),
        context_capsule_id: None,
    };

    let started = Instant::now();
    let mut process = Command::new(&command[0]);
    process
        .args(&command[1..])
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .kill_on_drop(true);
    // Isolate noninteractive jobs so cancelling a shell also kills its descendants.
    // Interactive jobs keep the foreground group to preserve terminal stdin/job control.
    let isolated_group = cfg!(unix) && !std::io::stdin().is_terminal();
    #[cfg(unix)]
    if isolated_group {
        process.process_group(0);
    }
    let mut child = process
        .spawn()
        .with_context(|| format!("Failed to spawn {}", command[0]))?;
    let url = format!("{base_url}/v1/tasks/emit");
    let mut client = None;
    let mut running_emit = None;
    let mut cancelled = Box::pin(cancellation());
    let mut interrupted = None;
    let status = if let Some(deadline) = started.checked_add(threshold) {
        let result = tokio::select! {
            result = tokio::time::timeout_at(deadline, child.wait()) => result,
            signal = cancelled.as_mut() => {
                interrupted = Some(128 + signal);
                Ok(stop_child(&mut child, isolated_group, signal).await)
            }
        };
        match result {
            Ok(status) => status?,
            Err(_) => {
                // Avoid a stale Running event if the child exited at the deadline.
                if let Some(status) = child.try_wait()? {
                    status
                } else {
                    client = super::api_client(EMIT_TIMEOUT_MS).ok();
                    if let Some(client) = &client {
                        running_emit = Some(tokio::spawn(emit(
                            client.clone(),
                            url.clone(),
                            task.clone(),
                        )));
                    }
                    loop {
                        tokio::select! {
                            status = child.wait() => break status?,
                            signal = cancelled.as_mut() => {
                                interrupted = Some(128 + signal);
                                break stop_child(&mut child, isolated_group, signal).await?;
                            }
                            _ = tokio::time::sleep(Duration::from_secs(60)) => {
                                if let Some(client) = &client {
                                    let _ = emit(client.clone(), url.clone(), task.clone()).await;
                                }
                            }
                        }
                    }
                }
            }
        }
    } else {
        // A u64 threshold can exceed Instant's range; it must not panic or stop work.
        tokio::select! {
            status = child.wait() => status?,
            signal = cancelled.as_mut() => {
                interrupted = Some(128 + signal);
                stop_child(&mut child, isolated_group, signal).await?
            }
        }
    };
    // Capture duration before waiting for telemetry, so HTTP latency is never included.
    let elapsed = started.elapsed();
    let duration_ms = elapsed.as_millis().min(u64::MAX as u128) as u64;
    let exit_code = interrupted.unwrap_or_else(|| exit_code(status));
    let succeeded = interrupted.is_none() && status.success();
    let surfaced = elapsed >= threshold || !succeeded;
    let mut monitoring_delivered = false;
    let mut monitoring_error = None;
    if surfaced {
        task.ttl_ms = None;
        let status_label = if succeeded { "Succeeded" } else { "Failed" };
        task.status = if succeeded {
            TaskStatus::Succeeded
        } else {
            TaskStatus::Failed
        };
        task.badge = Some(format!(
            "{} · {:.1}s",
            if succeeded {
                "0".into()
            } else {
                format!("exit {exit_code}")
            },
            elapsed.as_secs_f64()
        ));
        task.summary = format!(
            "{command_display} — exit {exit_code} · {:.1}s ({duration_ms} ms)",
            elapsed.as_secs_f64()
        );
        task.artifacts.push(ArtifactItem {
            id: format!("{}:result", task.id),
            task_id: task.id.clone(),
            space_id: task.space_id.clone(),
            kind: ArtifactKind::MetricSnapshot,
            title: format!("{} — {status_label}", task.title),
            summary: task.summary.clone(),
            uri: None,
            preview: Some(json!({
                "command": command,
                "cwd": cwd,
                "exit_code": exit_code,
                "duration_ms": duration_ms,
            })),
            context_capsule_id: None,
            actions: vec![],
            archived: false,
            inferred: false,
            created_at: now_ms(),
        });
        if let Some(pending) = running_emit {
            // Preserve request order; a delayed Running must not overwrite the result.
            let _ = pending.await;
        }
        let delivery = match client
            .map(Ok)
            .unwrap_or_else(|| super::api_client(EMIT_TIMEOUT_MS))
        {
            Ok(client) => emit(client, url, task.clone()).await,
            Err(error) => Err(error),
        };
        match delivery {
            Ok(()) => monitoring_delivered = true,
            Err(error) => {
                let message = format!("{error:#}")
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                eprintln!("[wrap] Monitoring was not delivered to liand: {message}");
                monitoring_error = Some(message);
            }
        }
    }
    if as_json || summary_file.is_some() {
        let summary = json!({
            "task_id": surfaced.then_some(task.id),
            "command": command,
            "cwd": cwd,
            "exit_code": exit_code,
            "duration_ms": duration_ms,
            "status": if succeeded { "succeeded" } else { "failed" },
            "surfaced": surfaced,
            "monitoring_delivered": monitoring_delivered,
            "monitoring_error": monitoring_error,
        });
        if let Some(file) = &mut summary_file {
            serde_json::to_writer(&mut *file, &summary)?;
            file.write_all(b"\n")?;
            file.flush()?;
        }
        if as_json {
            // Closed stdout must never change the wrapped command's exit status.
            let _ = writeln!(std::io::stdout().lock(), "{summary}");
        }
    }
    Ok(exit_code)
}

async fn stop_child(
    child: &mut tokio::process::Child,
    isolated_group: bool,
    signal: i32,
) -> std::io::Result<ExitStatus> {
    #[cfg(unix)]
    {
        let target = child.id().map(|pid| {
            if isolated_group {
                -(pid as libc::pid_t)
            } else {
                pid as libc::pid_t
            }
        });
        if let Some(target) = target {
            // Forward FIRST, allowing traps/cleanup to run before escalation.
            // SAFETY: target is this child, or its freshly isolated group, never ours.
            if unsafe { libc::kill(target, signal) } < 0 {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::ESRCH) {
                    return Err(error);
                }
            }
        }
        if let Ok(status) = tokio::time::timeout(Duration::from_secs(3), child.wait()).await {
            return status;
        }
        if let Some(target) = target {
            // SAFETY: same child/group as above; SIGKILL only after the grace period.
            if unsafe { libc::kill(target, libc::SIGKILL) } < 0 {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::ESRCH) {
                    return Err(error);
                }
            }
        }
        child.wait().await
    }
    #[cfg(not(unix))]
    {
        let _ = (isolated_group, signal); // Tokio's native Windows termination path.
        child.kill().await?;
        child.wait().await
    }
}

async fn cancellation() -> i32 {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            return tokio::select! {
                _ = tokio::signal::ctrl_c() => 2,
                _ = terminate.recv() => 15,
            };
        }
    }
    let _ = tokio::signal::ctrl_c().await;
    2
}

async fn emit(client: reqwest::Client, url: String, task: EmitTaskRequest) -> Result<()> {
    // Bounded by the client's short timeout; downtime/rejection never changes work's exit code.
    client.post(url).json(&task).send_daemon().await?;
    Ok(())
}

fn nonempty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

fn terminal_tty() -> Option<String> {
    #[cfg(unix)]
    for path in ["/dev/stdin", "/proc/self/fd/0"] {
        // Resolve /dev/stdin's fd symlink too; pipes/files are not terminal hints.
        if let Ok(path) = std::fs::read_link(path).and_then(std::fs::canonicalize) {
            let path = path.to_string_lossy();
            if path.starts_with("/dev/pts/") || path.starts_with("/dev/tty") {
                return Some(path.into_owned());
            }
        }
    }
    None
}

fn exit_code(status: ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return 128 + signal;
        }
    }
    1
}
