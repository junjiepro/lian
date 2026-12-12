use std::sync::Arc;

use lian_core::{ActionResult, WsServerFrame};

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
