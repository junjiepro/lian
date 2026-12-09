use std::process::Stdio;
use std::sync::Arc;

use lian_core::{ActionResult, WsServerFrame};
use tokio::process::Command;

use crate::collectors;
use crate::state::AppState;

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
        let _ = state.tx.send(WsServerFrame::ActionResult {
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
        "focus" => {
            let target_hint = if task.source_id == "orca" {
                "Orca"
            } else {
                task.payload
                    .get("cwd")
                    .and_then(|v| v.as_str())
                    .and_then(|p| std::path::Path::new(p).file_name().and_then(|s| s.to_str()))
                    .unwrap_or(&task.title)
            };
            let focused = try_focus_window(target_hint).await;
            ActionResult {
                ok: focused,
                task_id: task_id.into(),
                action_id: action_id.into(),
                message: if focused {
                    format!("Focused window matching `{target_hint}`")
                } else {
                    format!("Could not focus window `{target_hint}` on this desktop")
                },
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
                    message: format!("Forwarded action `{action_id}` to plugin `{}`", task.source_id),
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

    let _ = state.tx.send(WsServerFrame::ActionResult {
        result: result.clone(),
    });
    result
}

async fn try_focus_window(hint: &str) -> bool {
    #[cfg(target_os = "linux")]
    {
        if let Ok(st) = Command::new("wmctrl")
            .args(["-a", hint])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await
        {
            if st.success() {
                return true;
            }
        }
        if let Ok(st) = Command::new("xdotool")
            .args(["search", "--name", hint, "windowactivate"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await
        {
            if st.success() {
                return true;
            }
        }
        false
    }

    #[cfg(target_os = "windows")]
    {
        let h = hint.replace('\'', "''");
        let ps = format!(
            "$ws = New-Object -ComObject WScript.Shell; if ($ws.AppActivate('{h}')) {{ exit 0 }} else {{ exit 1 }}"
        );
        Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &ps])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await
            .map(|s| s.success())
            .unwrap_or(false)
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = hint;
        false
    }
}
