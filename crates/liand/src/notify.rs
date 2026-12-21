use std::process::Stdio;

use lian_core::{now_ms, TaskItem};
use tokio::process::Command;
use tracing::debug;

use crate::state::AppState;

const NOTIFY_COOLDOWN_MS: i64 = 30_000;

/// Fire-and-forget OS desktop notification when a task enters `waiting_input` (throttled & mute-aware).
pub fn maybe_notify_waiting(state: &AppState, task: &TaskItem) {
    maybe_notify(state, task, false);
}

/// Wrapped commands surface completion without pretending they need human input.
pub fn maybe_notify_completion(state: &AppState, task: &TaskItem) {
    maybe_notify(state, task, true);
}

fn maybe_notify(state: &AppState, task: &TaskItem, completion: bool) {
    if std::env::var("LIAN_NO_NOTIFY").ok().as_deref() == Some("1") {
        return;
    }
    if state.muted_tasks.contains(&task.id) {
        return;
    }

    let now = now_ms();
    if let Some(last) = state.last_notified.get(&task.id) {
        if now.saturating_sub(*last) < NOTIFY_COOLDOWN_MS {
            return;
        }
    }
    state.last_notified.insert(task.id.clone(), now);

    let is_zh = detect_zh_locale();
    let title = if is_zh {
        format!("涟 · {}", task.title)
    } else {
        format!("Lian · {}", task.title)
    };
    let body = if task.summary.is_empty() && completion {
        task.status.as_str().to_string()
    } else if task.summary.is_empty() {
        if is_zh {
            "等待你的输入或确认".to_string()
        } else {
            "Awaiting your input".to_string()
        }
    } else {
        task.summary.clone()
    };

    tokio::spawn(async move {
        send_os_notification(&title, &body).await;
    });
}

fn detect_zh_locale() -> bool {
    for key in ["LIAN_LANG", "LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = std::env::var(key) {
            let lower = val.trim().to_ascii_lowercase();
            if !lower.is_empty() {
                return lower.starts_with("zh");
            }
        }
    }
    false
}

async fn send_os_notification(title: &str, body: &str) {
    #[cfg(target_os = "linux")]
    {
        let res = Command::new("notify-send")
            .args(["-a", "Lian", "-u", "normal", title, body])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
        if let Err(e) = res {
            debug!("notify-send unavailable: {}", e);
        }
    }

    #[cfg(target_os = "windows")]
    {
        let t = title.replace('\'', "''");
        let b = body.replace('\'', "''");
        let ps = format!(
            "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null; \
             $xml = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02); \
             $nodes = $xml.GetElementsByTagName('text'); \
             $nodes[0].AppendChild($xml.CreateTextNode('{t}')) | Out-Null; \
             $nodes[1].AppendChild($xml.CreateTextNode('{b}')) | Out-Null; \
             $toast = [Windows.UI.Notifications.ToastNotification]::new($xml); \
             [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('Lian').Show($toast)"
        );
        let res = Command::new("powershell")
            // Avoid inheriting a PowerShell 7 module path into Windows PowerShell 5.1.
            .env_remove("PSModulePath")
            .args(["-NoProfile", "-NonInteractive", "-Command", &ps])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
        if let Err(e) = res {
            debug!("Windows toast notification unavailable: {}", e);
        }
    }

    #[cfg(target_os = "macos")]
    {
        let script = format!("display notification {:?} with title {:?}", body, title);
        let _ = Command::new("osascript")
            .args(["-e", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
    }
}
