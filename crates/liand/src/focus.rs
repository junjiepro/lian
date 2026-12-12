//! On-demand Deep Focus: no background process scans, timers, or desktop polling.
use std::process::Stdio;
use std::time::Duration;

use lian_core::{TaskItem, TerminalHint};
use tokio::process::Command;

const COMMAND_TIMEOUT: Duration = Duration::from_millis(1500);

pub async fn focus_task(task: &TaskItem) -> (bool, String) {
    let mut hint = task
        .telemetry
        .as_ref()
        .and_then(|t| t.terminal_hint.clone())
        .unwrap_or_default();
    hint.cwd = hint
        .cwd
        .or_else(|| task.telemetry.as_ref().and_then(|t| t.cwd.clone()))
        .or_else(|| payload_string(task, "cwd"));
    hint.pid = hint.pid.or_else(|| {
        task.payload
            .get("pid")
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok())
            .filter(|p| *p != 0)
    });
    hint.app = hint
        .app
        .or_else(|| payload_string(task, "terminal_app"))
        .or_else(|| {
            if task.source_id == "orca" {
                Some("Orca".into())
            } else {
                None
            }
        });
    hint.window_id = hint.window_id.or_else(|| payload_string(task, "window_id"));
    hint.tmux_pane = hint.tmux_pane.or_else(|| payload_string(task, "tmux_pane"));
    hint.zellij_session = hint
        .zellij_session
        .or_else(|| payload_string(task, "zellij_session"));
    let title = hint
        .cwd
        .as_deref()
        .and_then(|p| p.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next())
        .filter(|s| !s.is_empty())
        .or(hint.zellij_session.as_deref())
        .unwrap_or(&task.title);
    // Bound the entire fallback chain as well as each subprocess; a hung desktop helper
    // is killed on cancellation and can never stall the daemon's action loop.
    match tokio::time::timeout(COMMAND_TIMEOUT, focus_inner(&hint, title)).await {
        Ok(true) => (true, format!("Focused terminal for `{}`", task.title)),
        Ok(false) => (
            false,
            format!(
                "No matching terminal window found for `{}` on this desktop",
                task.title
            ),
        ),
        Err(_) => (false, "Terminal focus timed out after 1.5s".into()),
    }
}

fn payload_string(task: &TaskItem, key: &str) -> Option<String> {
    task.payload
        .get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
}

async fn focus_inner(hint: &TerminalHint, title: &str) -> bool {
    if let Some(pane) = hint.tmux_pane.as_deref().filter(|s| !s.is_empty()) {
        // Selecting a pane is not sufficient: also raise its outer terminal below.
        let _ = command_ok("tmux", &["select-window", "-t", pane]).await;
        let _ = command_ok("tmux", &["select-pane", "-t", pane]).await;
    }
    platform_focus(hint, title).await
}

fn command(program: &str, args: &[&str]) -> Command {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(target_os = "windows")]
    command.creation_flags(0x08000000); // CREATE_NO_WINDOW: never flash a PowerShell console.
    command
}

async fn command_ok(program: &str, args: &[&str]) -> bool {
    tokio::time::timeout(
        COMMAND_TIMEOUT,
        command(program, args).stdout(Stdio::null()).status(),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .is_some_and(|s| s.success())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn command_output(program: &str, args: &[&str]) -> Option<String> {
    let output = tokio::time::timeout(COMMAND_TIMEOUT, command(program, args).output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

#[cfg(target_os = "linux")]
fn pid_ancestry(pid: Option<u32>) -> Vec<u32> {
    let mut pids = Vec::with_capacity(16);
    let mut next = pid.unwrap_or(0);
    while next > 1 && pids.len() < 16 && !pids.contains(&next) {
        pids.push(next);
        // stat's comm may contain spaces and parentheses; only split after its final ')'.
        let Some(stat) = std::fs::read_to_string(format!("/proc/{next}/stat")).ok() else {
            break;
        };
        let Some(fields) = stat.rsplit_once(')').map(|(_, s)| s) else {
            break;
        };
        next = fields
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
    }
    pids
}

#[cfg(target_os = "linux")]
async fn platform_focus(hint: &TerminalHint, title: &str) -> bool {
    let pids = pid_ancestry(hint.pid);
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        if let Some(clients) = command_output("hyprctl", &["clients", "-j"])
            .await
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        {
            if let Some(clients) = clients.as_array() {
                let client = clients
                    .iter()
                    .filter_map(|v| {
                        match_rank(
                            hint,
                            title,
                            &pids,
                            v.get("address").and_then(|v| v.as_str()),
                            v.get("pid").and_then(|v| v.as_u64()),
                            v.get("class").and_then(|v| v.as_str()),
                            v.get("title").and_then(|v| v.as_str()),
                        )
                        .map(|rank| (rank, v))
                    })
                    .min_by_key(|(rank, _)| *rank);
                if let Some((_, client)) = client {
                    if let Some(address) =
                        client.get("address").and_then(|v| v.as_str()).filter(|s| {
                            s.starts_with("0x") && s[2..].bytes().all(|b| b.is_ascii_hexdigit())
                        })
                    {
                        if command_ok(
                            "hyprctl",
                            &["dispatch", "focuswindow", &format!("address:{address}")],
                        )
                        .await
                        {
                            return true;
                        }
                    }
                }
            }
        }
    }
    if std::env::var_os("SWAYSOCK").is_some() {
        if let Some(tree) = command_output("swaymsg", &["-t", "get_tree", "-r"])
            .await
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        {
            let mut windows = Vec::new();
            sway_windows(&tree, &mut windows);
            let target = windows
                .iter()
                .filter_map(|v| {
                    let id = v.get("id").and_then(|v| v.as_u64())?;
                    let id_string = id.to_string();
                    match_rank(
                        hint,
                        title,
                        &pids,
                        Some(&id_string),
                        v.get("pid").and_then(|v| v.as_u64()),
                        v.get("app_id")
                            .or_else(|| v.pointer("/window_properties/class"))
                            .and_then(|v| v.as_str()),
                        v.get("name").and_then(|v| v.as_str()),
                    )
                    .map(|rank| (rank, id))
                })
                .min_by_key(|(rank, _)| *rank);
            if let Some((_, id)) = target {
                if command_ok("swaymsg", &[&format!("[con_id={id}] focus")]).await {
                    return true;
                }
            }
        }
    }
    if let Some(id) = hint.window_id.as_deref().filter(|id| valid_window_id(id)) {
        if command_ok("wmctrl", &["-i", "-a", id]).await
            || command_ok("xdotool", &["windowactivate", "--sync", id]).await
        {
            return true;
        }
    }
    if !pids.is_empty() {
        if let Some(windows) = command_output("wmctrl", &["-lp"]).await {
            for pid in &pids {
                let id = windows.lines().find_map(|line| {
                    let mut fields = line.split_whitespace();
                    let id = fields.next()?;
                    fields.next()?;
                    (fields.next()?.parse::<u32>().ok() == Some(*pid)).then_some(id)
                });
                if let Some(id) = id {
                    if valid_window_id(id) && command_ok("wmctrl", &["-i", "-a", id]).await {
                        return true;
                    }
                }
            }
        }
        for pid in &pids {
            if command_ok(
                "xdotool",
                &[
                    "search",
                    "--onlyvisible",
                    "--pid",
                    &pid.to_string(),
                    "windowactivate",
                    "--sync",
                ],
            )
            .await
            {
                return true;
            }
        }
    }
    if !title.is_empty()
        && (command_ok("wmctrl", &["-a", title]).await
            || command_ok(
                "xdotool",
                &[
                    "search",
                    "--onlyvisible",
                    "--name",
                    &regex_literal(title),
                    "windowactivate",
                    "--sync",
                ],
            )
            .await)
    {
        return true;
    }
    if let Some(app) = hint.app.as_deref().filter(|s| !s.is_empty()) {
        if command_ok("wmctrl", &["-x", "-a", app]).await
            || command_ok(
                "xdotool",
                &[
                    "search",
                    "--onlyvisible",
                    "--class",
                    &regex_literal(app),
                    "windowactivate",
                    "--sync",
                ],
            )
            .await
        {
            return true;
        }
    }
    false
}

#[cfg(target_os = "linux")]
fn valid_window_id(id: &str) -> bool {
    let digits = id.strip_prefix("0x").unwrap_or(id);
    !digits.is_empty()
        && digits.bytes().all(|b| {
            if id.starts_with("0x") {
                b.is_ascii_hexdigit()
            } else {
                b.is_ascii_digit()
            }
        })
}

#[cfg(target_os = "linux")]
fn match_rank(
    hint: &TerminalHint,
    title: &str,
    pids: &[u32],
    id: Option<&str>,
    pid: Option<u64>,
    app: Option<&str>,
    window_title: Option<&str>,
) -> Option<usize> {
    if hint
        .window_id
        .as_deref()
        .is_some_and(|wanted| id.is_some_and(|id| id.eq_ignore_ascii_case(wanted)))
    {
        return Some(0);
    }
    if let Some(rank) = pid
        .and_then(|p| u32::try_from(p).ok())
        .and_then(|pid| pids.iter().position(|p| *p == pid))
    {
        return Some(rank + 1);
    }
    if !title.is_empty()
        && window_title.is_some_and(|s| s.to_lowercase().contains(&title.to_lowercase()))
    {
        return Some(20);
    }
    if hint
        .app
        .as_deref()
        .is_some_and(|wanted| app.is_some_and(|s| s.eq_ignore_ascii_case(wanted)))
    {
        return Some(21);
    }
    None
}

#[cfg(target_os = "linux")]
fn sway_windows<'a>(node: &'a serde_json::Value, out: &mut Vec<&'a serde_json::Value>) {
    if node.get("app_id").is_some_and(|v| !v.is_null())
        || node.get("window").is_some_and(|v| !v.is_null())
    {
        out.push(node);
    }
    for key in ["nodes", "floating_nodes"] {
        if let Some(children) = node.get(key).and_then(|v| v.as_array()) {
            for child in children {
                sway_windows(child, out);
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn regex_literal(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if ".^$*+?()[]{}|\\".contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

#[cfg(target_os = "macos")]
async fn platform_focus(hint: &TerminalHint, title: &str) -> bool {
    let app = hint.app.as_deref().unwrap_or("").to_ascii_lowercase();
    if app.contains("wezterm") {
        if let Some(id) = hint.window_id.as_deref() {
            if command_ok("wezterm", &["cli", "activate-pane", "--pane-id", id]).await {
                return activate_macos_app("com.github.wez.wezterm").await;
            }
        } else if let Some(panes) = command_output("wezterm", &["cli", "list", "--format", "json"])
            .await
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        {
            if let Some(pane) = panes.as_array().and_then(|panes| {
                panes.iter().find(|pane| {
                    pane.get("title")
                        .and_then(|v| v.as_str())
                        .is_some_and(|s| s.contains(title))
                        || hint.cwd.as_deref().is_some_and(|cwd| {
                            pane.get("cwd")
                                .and_then(|v| v.as_str())
                                .is_some_and(|s| s.ends_with(cwd))
                        })
                })
            }) {
                if let Some(id) = pane.get("pane_id").and_then(|v| v.as_u64()) {
                    if command_ok(
                        "wezterm",
                        &["cli", "activate-pane", "--pane-id", &id.to_string()],
                    )
                    .await
                    {
                        return activate_macos_app("com.github.wez.wezterm").await;
                    }
                }
            }
        }
    }
    if app.contains("kitty") {
        if let Some(id) = hint
            .window_id
            .as_deref()
            .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
        {
            if command_ok(
                "kitty",
                &["@", "focus-window", "--match", &format!("id:{id}")],
            )
            .await
            {
                return activate_macos_app("net.kovidgoyal.kitty").await;
            }
        } else if let Some(pid) = hint.pid {
            if command_ok(
                "kitty",
                &["@", "focus-window", "--match", &format!("pid:{pid}")],
            )
            .await
            {
                return activate_macos_app("net.kovidgoyal.kitty").await;
            }
        }
    }
    if app.contains("code") || app.contains("cursor") {
        if let Some(cwd) = hint.cwd.as_deref() {
            let program = if app.contains("cursor") {
                "cursor"
            } else {
                "code"
            };
            if command_ok(program, &["--reuse-window", "--", cwd]).await {
                return true;
            }
        }
    }
    let bundle = if app.contains("ghostty") {
        "com.mitchellh.ghostty"
    } else if app.contains("iterm") {
        "com.googlecode.iterm2"
    } else if app == "terminal" || app == "apple_terminal" || app == "terminal.app" {
        "com.apple.Terminal"
    } else if app.contains("warp") {
        "dev.warp.Warp-Stable"
    } else if app.contains("cursor") {
        "com.todesktop.230313mzl4w4u92"
    } else if app.contains("code") {
        "com.microsoft.VSCode"
    } else {
        ""
    };
    if !bundle.is_empty() {
        return activate_macos_app(bundle).await;
    }
    if !app.is_empty() {
        // Names are data in a quoted AppleScript literal, never executable source.
        let name = hint
            .app
            .as_deref()
            .unwrap_or("")
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace(['\r', '\n'], " ");
        if command_ok(
            "osascript",
            &["-e", &format!("tell application \"{name}\" to activate")],
        )
        .await
        {
            return true;
        }
    }
    if let Some(pid) = hint.pid {
        return command_ok("osascript", &["-e", &format!("tell application \"System Events\" to set frontmost of first process whose unix id is {pid} to true")]).await;
    }
    false
}

#[cfg(target_os = "macos")]
async fn activate_macos_app(bundle: &str) -> bool {
    command_ok(
        "osascript",
        &[
            "-e",
            &format!("tell application id \"{bundle}\" to activate"),
        ],
    )
    .await
}

#[cfg(target_os = "windows")]
async fn platform_focus(hint: &TerminalHint, title: &str) -> bool {
    let quote = |s: &str| s.replace('\'', "''");
    let pid = hint.pid.unwrap_or(0);
    let window = quote(hint.window_id.as_deref().unwrap_or(""));
    let title = quote(title);
    let app = quote(hint.app.as_deref().unwrap_or(""));
    let script = format!(
        r#"
$ErrorActionPreference = 'Stop'
Add-Type @'
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class LianFocus {{
    public delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr l);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr h, int n);
    [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
    public static bool Focus(long window, uint[] pids, string title, string app) {{
        IntPtr best = IntPtr.Zero; int bestRank = int.MaxValue;
        EnumWindows((h, l) => {{
            if (!IsWindowVisible(h)) return true;
            uint pid; GetWindowThreadProcessId(h, out pid);
            int rank = int.MaxValue;
            if (window != 0 && h.ToInt64() == window) rank = 0;
            int index = Array.IndexOf(pids, pid); if (index >= 0) rank = Math.Min(rank, index + 1);
            var text = new StringBuilder(1024); GetWindowText(h, text, text.Capacity);
            string name = text.ToString();
            if (title.Length > 0 && name.IndexOf(title, StringComparison.OrdinalIgnoreCase) >= 0) rank = Math.Min(rank, 20);
            if (app.Length > 0 && name.IndexOf(app, StringComparison.OrdinalIgnoreCase) >= 0) rank = Math.Min(rank, 21);
            if (rank < bestRank) {{ bestRank = rank; best = h; }}
            return true;
        }}, IntPtr.Zero);
        if (best == IntPtr.Zero) return false;
        ShowWindow(best, 9); return SetForegroundWindow(best);
    }}
}}
'@
$pids = @(); $current = [uint32]{pid}
for ($i = 0; $current -gt 0 -and $i -lt 16 -and $pids -notcontains $current; $i++) {{
    $pids += $current
    $process = Get-CimInstance Win32_Process -Filter "ProcessId=$current" -ErrorAction SilentlyContinue
    if ($null -eq $process) {{ break }}
    $current = [uint32]$process.ParentProcessId
}}
$window = [long]0
try {{ if ('{window}'.StartsWith('0x')) {{ $window = [Convert]::ToInt64('{window}'.Substring(2), 16) }}
       elseif ('{window}' -ne '') {{ $window = [long]::Parse('{window}') }} }} catch {{}}
if ([LianFocus]::Focus($window, [uint32[]]$pids, '{title}', '{app}')) {{ exit 0 }} else {{ exit 1 }}
"#
    );
    command_ok(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", &script],
    )
    .await
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
async fn platform_focus(_hint: &TerminalHint, _title: &str) -> bool {
    false
}
