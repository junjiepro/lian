use std::sync::Arc;

use lian_core::{now_ms, ActionResult, TaskItem, WsServerFrame};
use serde_json::json;

use crate::collectors;
use crate::state::AppState;

/// User-authorized graceful stop. OS identity checks and audit I/O stay off Tokio workers.
pub async fn stop_task_process(state: &Arc<AppState>, task: &TaskItem) -> ActionResult {
    let worker = Arc::clone(state);
    let snapshot = task.clone();
    match tokio::task::spawn_blocking(move || {
        let outcome = signal_task_process(&worker, &snapshot);
        let ok = outcome.is_ok();
        let message = outcome
            .map(|pid| format!("Sent graceful interrupt to verified process {pid}"))
            .unwrap_or_else(|error| error);
        worker.record_audit("local", "task.stop_process", &snapshot.id, ok, &message);
        if ok {
            worker.mutate_task(&snapshot.id, |current| {
                let mut current = current?;
                if current.node_id != snapshot.node_id
                    || crate::guardrails::task_pid(&current)
                        != crate::guardrails::task_pid(&snapshot)
                    || current
                        .payload
                        .get("procStart")
                        .and_then(crate::guardrails::value_u64)
                        != snapshot
                            .payload
                            .get("procStart")
                            .and_then(crate::guardrails::value_u64)
                {
                    return None;
                }
                if !current.payload.is_object() {
                    current.payload = json!({});
                }
                if !current
                    .payload
                    .get("_meta")
                    .is_some_and(serde_json::Value::is_object)
                {
                    current.payload["_meta"] = json!({});
                }
                current.payload["_meta"]["stopped_at"] = json!(now_ms());
                Some(current)
            });
        }
        ActionResult {
            ok,
            task_id: snapshot.id,
            action_id: "stop_process".into(),
            message,
        }
    })
    .await
    {
        Ok(result) => result,
        Err(error) => ActionResult {
            ok: false,
            task_id: task.id.clone(),
            action_id: "stop_process".into(),
            message: format!("Process stop worker failed: {error}"),
        },
    }
}

fn signal_task_process(state: &AppState, task: &TaskItem) -> Result<u32, String> {
    use crate::guardrails::{local_pid_domain, task_pid, value_u64};
    if task.node_id != state.node.node_id {
        return Err("Refusing to stop a process on a non-local node".into());
    }
    let pid = task_pid(task).ok_or("Missing or invalid local process PID")?;
    if pid <= 1 || pid == std::process::id() || pid > i32::MAX as u32 {
        return Err("Refusing to interrupt PID 0, PID 1, the daemon, or an invalid PID".into());
    }
    if !local_pid_domain(task, Some(&state.node.hostname)) {
        return Err("Process PID domain does not match this local node".into());
    }
    let expected = task
        .payload
        .get("procStart")
        .and_then(value_u64)
        .ok_or("Missing procStart; cannot verify process identity")?;
    let actual = process_start(pid)?;
    if actual != expected {
        return Err("Process start time mismatch; refusing to interrupt a recycled PID".into());
    }
    interrupt_process(pid)?;
    Ok(pid)
}

#[cfg(target_os = "linux")]
fn process_start(pid: u32) -> Result<u64, String> {
    use std::io::Read;
    let mut stat = String::new();
    std::fs::File::open(format!("/proc/{pid}/stat"))
        .and_then(|file| file.take(4096).read_to_string(&mut stat))
        .map_err(|error| format!("Cannot verify process {pid}: {error}"))?;
    // comm can contain spaces and ')'; field 22 is raw clock ticks since boot.
    let mut fields = stat
        .get(stat.rfind(')').ok_or("Invalid process stat")? + 1..)
        .ok_or("Invalid process stat")?
        .split_whitespace();
    if matches!(fields.next(), Some("Z" | "X")) {
        return Err("Process has already exited".into());
    }
    fields
        .nth(18)
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| "Cannot read process start time".into())
}

#[cfg(not(target_os = "linux"))]
fn process_start(pid: u32) -> Result<u64, String> {
    use sysinfo::{Pid, ProcessStatus, ProcessesToUpdate, System};
    let pid = Pid::from_u32(pid);
    let mut system = System::new();
    system.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
    system
        .process(pid)
        .filter(|process| {
            !matches!(
                process.status(),
                ProcessStatus::Zombie | ProcessStatus::Dead
            )
        })
        .map(|process| process.start_time())
        .ok_or_else(|| "Cannot verify process: exited or inaccessible".into())
}

#[cfg(unix)]
fn interrupt_process(pid: u32) -> Result<(), String> {
    // SAFETY: a positive non-daemon PID and its live start time were verified immediately above.
    if unsafe { libc::kill(pid as libc::pid_t, libc::SIGINT) } == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    Err(match error.raw_os_error() {
        Some(libc::ESRCH) => "Process exited before the interrupt could be sent".into(),
        Some(libc::EPERM) => "Permission denied interrupting this process".into(),
        _ => format!("Could not interrupt process: {error}"),
    })
}

#[cfg(windows)]
fn interrupt_process(pid: u32) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let output = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string()])
        .creation_flags(0x08000000) // CREATE_NO_WINDOW; never /F.
        .output()
        .map_err(|error| format!("Could not request graceful process stop: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "Graceful taskkill failed: {} {}",
            String::from_utf8_lossy(&output.stdout).trim(),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

/// Invoke an action on a local or remote task.
pub async fn invoke_action(state: &Arc<AppState>, task_id: &str, action_id: &str) -> ActionResult {
    let task = match state.tasks.get(task_id) {
        Some(t) => t.value().clone(),
        None => {
            return ActionResult {
                ok: false,
                task_id: task_id.to_string(),
                action_id: action_id.to_string(),
                message: format!("Task `{task_id}` not found"),
            };
        }
    };

    // If task belongs to a remote node, forward over direct Peer Mesh or Supabase Cloud!
    if task.node_id != state.node.node_id {
        let res = if state.peer_senders.contains_key(&task.node_id) {
            state
                .forward_remote_action(&task.node_id, task_id, action_id)
                .await
        } else if state.cloud.is_authenticated() {
            state
                .cloud
                .dispatch_remote_action(state, &task.node_id, task_id, action_id)
                .await
        } else {
            state
                .forward_remote_action(&task.node_id, task_id, action_id)
                .await
        };
        state.broadcast(WsServerFrame::ActionResult {
            result: res.clone(),
        });
        return res;
    }

    let result = match action_id {
        "rerun" | "refresh" => {
            if let Some(src) = state.sources.get(&task.source_id).map(|s| s.clone()) {
                collectors::run_source_once(state, &src).await;
                ActionResult {
                    ok: true,
                    task_id: task_id.into(),
                    action_id: action_id.into(),
                    message: format!("Refreshed source `{}`", src.name),
                }
            } else if state.plugins.send_refresh(&task.source_id).await {
                ActionResult {
                    ok: true,
                    task_id: task_id.into(),
                    action_id: action_id.into(),
                    message: format!("Sent refresh to plugin `{}`", task.source_id),
                }
            } else {
                ActionResult {
                    ok: false,
                    task_id: task_id.into(),
                    action_id: action_id.into(),
                    message: format!("Source `{}` not found", task.source_id),
                }
            }
        }
        "dismiss" => {
            state.remove_task(task_id);
            ActionResult {
                ok: true,
                task_id: task_id.into(),
                action_id: action_id.into(),
                message: "Task dismissed".into(),
            }
        }
        "mute" => {
            let now_muted = if state.muted_tasks.contains(task_id) {
                state.muted_tasks.remove(task_id);
                false
            } else {
                state.muted_tasks.insert(task_id.to_string());
                true
            };
            ActionResult {
                ok: true,
                task_id: task_id.into(),
                action_id: action_id.into(),
                message: if now_muted {
                    "Muted alerts for task".into()
                } else {
                    "Unmuted alerts for task".into()
                },
            }
        }
        "distill_handoff" => {
            let capsule = state
                .context
                .distill_task(
                    state,
                    lian_core::DistillContextRequest {
                        task_id: task_id.into(),
                        ..Default::default()
                    },
                )
                .await;
            match capsule {
                Ok(capsule) => ActionResult {
                    ok: true,
                    task_id: task_id.into(),
                    action_id: action_id.into(),
                    message: format!(
                        "Distilled context capsule `{}` — ready for a fresh-session handoff",
                        capsule.id
                    ),
                },
                Err(error) => ActionResult {
                    ok: false,
                    task_id: task_id.into(),
                    action_id: action_id.into(),
                    message: error.to_string(),
                },
            }
        }
        "stop_process" => stop_task_process(state, &task).await,
        "acp_rewind" | "acp_fork" | "acp_resume" => {
            state.acp.invoke_capability_action(&task, action_id).await
        }
        "focus" => {
            let (focused, message) = crate::focus::focus_task(&task).await;
            ActionResult {
                ok: focused,
                task_id: task_id.into(),
                action_id: action_id.into(),
                message,
            }
        }
        _ => {
            // Try forwarding custom action to an L2 stdio JSON-RPC plugin!
            if state
                .plugins
                .send_action(&task.source_id, task_id, action_id)
                .await
            {
                ActionResult {
                    ok: true,
                    task_id: task_id.into(),
                    action_id: action_id.into(),
                    message: format!(
                        "Forwarded action `{action_id}` to plugin `{}`",
                        task.source_id
                    ),
                }
            } else {
                ActionResult {
                    ok: false,
                    task_id: task_id.into(),
                    action_id: action_id.into(),
                    message: format!("Unsupported action `{action_id}`"),
                }
            }
        }
    };

    state.broadcast(WsServerFrame::ActionResult {
        result: result.clone(),
    });
    result
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn guardrails_stop_verifies_a_real_child_process() {
        use crate::spaces::tests::{TestState, TEST_ENV};
        let _env = TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let fixture = TestState::new();
        let mut child = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        let pid = child.id();
        let start = process_start(pid).unwrap();
        let mut task: TaskItem = serde_json::from_value(json!({
            "id": "stop-child", "node_id": fixture.state.node.node_id, "source_id": "wrap", "kind": "agent.session",
            "title": "Child", "status": "running", "severity": "info", "badge": "", "summary": "", "updated_at": now_ms(),
            "payload": {"pid": pid, "pidDomain": "linux"}
        })).unwrap();
        assert!(!stop_task_process(&fixture.state, &task).await.ok);
        task.payload["procStart"] = json!(start + 1);
        assert!(!stop_task_process(&fixture.state, &task).await.ok);
        task.payload["procStart"] = json!(start);
        task.payload["pidDomain"] = json!("remote");
        assert!(!stop_task_process(&fixture.state, &task).await.ok);
        task.payload["pidDomain"] = json!("linux");
        assert!(child.try_wait().unwrap().is_none());
        fixture.state.upsert_task(task.clone());
        let result = invoke_action(&fixture.state, &task.id, "stop_process").await;
        assert!(result.ok, "{}", result.message);
        assert!(fixture
            .state
            .tasks
            .get(&task.id)
            .unwrap()
            .payload
            .pointer("/_meta/stopped_at")
            .is_some());
        let mut exit = None;
        for _ in 0..100 {
            exit = child.try_wait().unwrap();
            if exit.is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        if exit.is_none() {
            let _ = child.kill();
            let _ = child.wait();
        }
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(exit.and_then(|exit| exit.signal()), Some(libc::SIGINT));
    }
}
