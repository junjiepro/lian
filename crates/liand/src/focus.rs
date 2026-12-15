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
    for (field, key) in [
        (&mut hint.window_id, "window_id"),
        (&mut hint.tmux_pane, "tmux_pane"),
        (&mut hint.zellij_session, "zellij_session"),
        (&mut hint.tty, "tty"),
        (&mut hint.wt_session, "wt_session"),
        (&mut hint.iterm_session_id, "iterm_session_id"),
        (&mut hint.wezterm_pane, "wezterm_pane"),
        (&mut hint.kitty_window_id, "kitty_window_id"),
        (&mut hint.wsl_distro, "wsl_distro"),
    ] {
        if field.as_deref().is_none_or(|s| s.trim().is_empty()) {
            *field = payload_string(task, key);
        }
    }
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
    let value = task.payload.get(key)?;
    value
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| value.as_u64().map(|n| n.to_string()))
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

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn focus_panes(hint: &TerminalHint) -> (bool, bool) {
    let mut wezterm = false;
    let mut kitty = false;
    if let Some(id) = hint.wezterm_pane.as_deref().filter(|id| decimal_id(id)) {
        wezterm = command_ok("wezterm", &["cli", "activate-pane", "--pane-id", id]).await;
    }
    if let Some(id) = hint.kitty_window_id.as_deref().filter(|id| decimal_id(id)) {
        kitty = command_ok(
            "kitty",
            &["@", "focus-window", "--match", &format!("id:{id}")],
        )
        .await;
    }
    (wezterm, kitty)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn decimal_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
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
    // Pane selection alone is not success: the outer window still needs to be raised.
    let _ = focus_panes(hint).await;
    if inside_wsl() && focus_wsl(hint, title).await {
        return true;
    }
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
    if std::env::var_os("NIRI_SOCKET").is_some() {
        if let Some(windows) = command_output("niri", &["msg", "--json", "windows"])
            .await
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        {
            if let Some(id) = json_window(hint, title, &pids, &windows, "app_id") {
                if command_ok(
                    "niri",
                    &["msg", "action", "focus-window", "--id", &id.to_string()],
                )
                .await
                {
                    return true;
                }
            }
        }
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        if let Some(id) = hint.window_id.as_deref().filter(|id| kde_window_id(id)) {
            if command_ok("kdotool", &["windowactivate", id]).await {
                return true;
            }
        }
        for pid in &pids {
            if kde_focus("--pid", &pid.to_string()).await {
                return true;
            }
        }
        if !title.is_empty() && kde_focus("--name", &regex_literal(title)).await {
            return true;
        }
        if let Some(app) = hint.app.as_deref().filter(|s| !s.is_empty()) {
            if kde_focus("--class", &regex_literal(app)).await {
                return true;
            }
        }
        if let Some(windows) = gnome_call("List", None).await.and_then(|s| gdbus_json(&s)) {
            if let Some(id) = json_window(hint, title, &pids, &windows, "wm_class") {
                if u32::try_from(id).is_ok()
                    && gnome_call("Activate", Some(&id.to_string()))
                        .await
                        .is_some()
                {
                    return true;
                }
            }
        }
        if !title.is_empty()
            && command_ok("wlrctl", &["toplevel", "focus", &format!("title:{title}")]).await
        {
            return true;
        }
        if let Some(app) = hint.app.as_deref().filter(|s| !s.is_empty()) {
            if command_ok("wlrctl", &["toplevel", "focus", &format!("app_id:{app}")]).await {
                return true;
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
fn json_window(
    hint: &TerminalHint,
    title: &str,
    pids: &[u32],
    windows: &serde_json::Value,
    class: &str,
) -> Option<u64> {
    windows
        .as_array()?
        .iter()
        .filter_map(|window| {
            let id = window.get("id")?.as_u64()?;
            match_rank(
                hint,
                title,
                pids,
                Some(&id.to_string()),
                window.get("pid").and_then(|v| v.as_u64()),
                window.get(class).and_then(|v| v.as_str()),
                window.get("title").and_then(|v| v.as_str()),
            )
            .map(|rank| (rank, id))
        })
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, id)| id)
}

#[cfg(target_os = "linux")]
async fn kde_focus(flag: &str, value: &str) -> bool {
    let args = if flag == "--pid" {
        vec!["search", flag, value]
    } else {
        vec!["search", flag, "--", value]
    };
    if let Some(windows) = command_output("kdotool", &args).await {
        for id in windows
            .lines()
            .map(str::trim)
            .filter(|id| kde_window_id(id))
        {
            if command_ok("kdotool", &["windowactivate", id]).await {
                return true;
            }
        }
    }
    false
}

#[cfg(target_os = "linux")]
fn kde_window_id(id: &str) -> bool {
    let uuid = id
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or(id);
    valid_window_id(id)
        || (uuid.len() == 36
            && uuid.bytes().enumerate().all(|(i, b)| {
                if [8, 13, 18, 23].contains(&i) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            }))
}

#[cfg(target_os = "linux")]
async fn gnome_call(method: &str, id: Option<&str>) -> Option<String> {
    let method = format!("org.gnome.Shell.Extensions.Windows.{method}");
    let mut args = vec![
        "call",
        "--session",
        "--dest",
        "org.gnome.Shell",
        "--object-path",
        "/org/gnome/Shell/Extensions/Windows",
        "--method",
        &method,
    ];
    if let Some(id) = id {
        args.push(id);
    }
    command_output("gdbus", &args).await
}

#[cfg(target_os = "linux")]
fn gdbus_json(output: &str) -> Option<serde_json::Value> {
    // gdbus prints a GVariant tuple containing a quoted, escaped JSON string.
    let mut chars = output.trim().strip_prefix('(')?.trim_start().chars();
    let quote = chars.next()?;
    if !['\'', '"'].contains(&quote) {
        return None;
    }
    let mut json = String::new();
    while let Some(c) = chars.next() {
        if c == quote {
            return serde_json::from_str(&json).ok();
        }
        json.push(if c == '\\' {
            match chars.next()? {
                '\\' => '\\',
                '\'' => '\'',
                '"' => '"',
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                'b' => '\u{8}',
                'f' => '\u{c}',
                _ => return None,
            }
        } else {
            c
        });
    }
    None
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

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn window_number(id: &str) -> Option<u64> {
    match id.strip_prefix("0x").or_else(|| id.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => id.parse().ok(),
    }
    .filter(|n| *n != 0)
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn contains_text(text: &str, wanted: &str) -> bool {
    !wanted.trim().is_empty() && text.to_lowercase().contains(&wanted.to_lowercase())
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn match_rank(
    hint: &TerminalHint,
    title: &str,
    pids: &[u32],
    id: Option<&str>,
    pid: Option<u64>,
    app: Option<&str>,
    window_title: Option<&str>,
) -> Option<usize> {
    if hint.window_id.as_deref().is_some_and(|wanted| {
        id.is_some_and(|id| {
            id.eq_ignore_ascii_case(wanted)
                || window_number(wanted).is_some_and(|n| window_number(id) == Some(n))
        })
    }) {
        return Some(0);
    }
    if let Some(rank) = pid
        .and_then(|p| u32::try_from(p).ok())
        .and_then(|pid| pids.iter().position(|p| *p == pid))
    {
        return Some(rank + 1);
    }
    if hint
        .wt_session
        .as_deref()
        .is_some_and(|wanted| window_title.is_some_and(|s| contains_text(s, wanted)))
    {
        return Some(20);
    }
    if window_title.is_some_and(|s| {
        contains_text(s, title) || hint.cwd.as_deref().is_some_and(|cwd| contains_text(s, cwd))
    }) {
        return Some(21);
    }
    if hint.app.as_deref().is_some_and(|wanted| {
        app.is_some_and(|s| contains_text(s, wanted))
            || window_title.is_some_and(|s| contains_text(s, wanted))
    }) {
        return Some(22);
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

#[cfg(target_os = "linux")]
fn inside_wsl() -> bool {
    static WSL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *WSL.get_or_init(|| {
        std::env::var_os("WSL_INTEROP").is_some()
            || std::env::var_os("WSL_DISTRO_NAME").is_some()
            || std::fs::read_to_string("/proc/version")
                .is_ok_and(|s| s.to_ascii_lowercase().contains("microsoft"))
    })
}

#[cfg(target_os = "linux")]
async fn focus_wsl(hint: &TerminalHint, title: &str) -> bool {
    if let Some(id) = hint.wezterm_pane.as_deref().filter(|id| decimal_id(id)) {
        if command_ok("wezterm.exe", &["cli", "activate-pane", "--pane-id", id]).await {
            return true;
        }
    }
    let powershell = std::env::var_os("PATH")
        .and_then(|paths| {
            std::env::split_paths(&paths)
                .map(|p| p.join("powershell.exe"))
                .find(|p| p.is_file())
        })
        .unwrap_or_else(|| "/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe".into());
    let distro = hint
        .wsl_distro
        .clone()
        .or_else(|| std::env::var("WSL_DISTRO_NAME").ok())
        .unwrap_or_default();
    let mut command = command(
        &powershell.to_string_lossy(),
        &[
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            WSL_FOCUS_SCRIPT,
        ],
    );
    let keys = [
        "LIAN_FOCUS_TITLE",
        "LIAN_FOCUS_APP",
        "LIAN_FOCUS_DISTRO",
        "LIAN_FOCUS_WT_SESSION",
    ];
    // WSL does not export arbitrary Linux environment variables to Win32 children.
    let mut wslenv = std::env::var("WSLENV")
        .unwrap_or_default()
        .split(':')
        .filter(|s| !s.is_empty() && !keys.contains(&s.split('/').next().unwrap_or("")))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    wslenv.extend(keys.iter().map(|key| format!("{key}/w")));
    command
        .env("WSLENV", wslenv.join(":"))
        .env(keys[0], title)
        .env(keys[1], hint.app.as_deref().unwrap_or(""))
        .env(keys[2], distro)
        .env(keys[3], hint.wt_session.as_deref().unwrap_or(""));
    tokio::time::timeout(COMMAND_TIMEOUT, command.stdout(Stdio::null()).status())
        .await
        .ok()
        .and_then(Result::ok)
        .is_some_and(|s| s.success())
}

#[cfg(target_os = "linux")]
const WSL_FOCUS_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
Add-Type @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class LianHostFocus {
    delegate bool EnumProc(IntPtr h, IntPtr l);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr l);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr h, int n);
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, IntPtr pid);
    [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
    [DllImport("user32.dll")] static extern bool AttachThreadInput(uint a, uint b, bool attach);
    [DllImport("user32.dll")] static extern bool BringWindowToTop(IntPtr h);
    [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
    static bool Has(string s, string value) { return value.Length > 0 && s.IndexOf(value, StringComparison.OrdinalIgnoreCase) >= 0; }
    public static bool Focus() {
        string title = Environment.GetEnvironmentVariable("LIAN_FOCUS_TITLE") ?? "";
        string app = Environment.GetEnvironmentVariable("LIAN_FOCUS_APP") ?? "";
        string distro = Environment.GetEnvironmentVariable("LIAN_FOCUS_DISTRO") ?? "";
        string session = Environment.GetEnvironmentVariable("LIAN_FOCUS_WT_SESSION") ?? "";
        if (app.Equals("vscode", StringComparison.OrdinalIgnoreCase)) app = "Visual Studio Code";
        IntPtr best = IntPtr.Zero; int bestRank = int.MaxValue;
        EnumWindows((h, l) => {
            if (!IsWindowVisible(h)) return true;
            var text = new StringBuilder(1024); GetWindowTextW(h, text, text.Capacity);
            var cls = new StringBuilder(256); GetClassNameW(h, cls, cls.Capacity);
            string name = text.ToString(), kind = cls.ToString();
            int rank = Has(name, session) ? 0 : Has(name, title) ? 1 : Has(name, distro) ? 2 :
                Has(name, app) || Has(kind, app) ? 3 :
                kind == "CASCADIA_HOSTING_WINDOW_CLASS" || kind == "WindowsTerminal" ? 4 : int.MaxValue;
            if (rank < bestRank) { bestRank = rank; best = h; }
            return true;
        }, IntPtr.Zero);
        if (best == IntPtr.Zero) return false;
        if (IsIconic(best)) ShowWindow(best, 9);
        uint current = GetCurrentThreadId();
        uint foreground = GetWindowThreadProcessId(GetForegroundWindow(), IntPtr.Zero);
        bool attached = foreground != 0 && foreground != current && AttachThreadInput(current, foreground, true);
        try { BringWindowToTop(best); return SetForegroundWindow(best) || GetForegroundWindow() == best; }
        finally { if (attached) AttachThreadInput(current, foreground, false); }
    }
}
'@
if ([LianHostFocus]::Focus()) { exit 0 } else { exit 1 }
"#;

#[cfg(target_os = "macos")]
async fn platform_focus(hint: &TerminalHint, title: &str) -> bool {
    let app = hint.app.as_deref().unwrap_or("").to_ascii_lowercase();
    let (wezterm, kitty) = focus_panes(hint).await;
    if wezterm && activate_macos_app("com.github.wez.wezterm").await {
        return true;
    }
    if kitty && activate_macos_app("net.kovidgoyal.kitty").await {
        return true;
    }
    if app.contains("wezterm")
        || app.contains("kitty")
        || hint.wezterm_pane.is_some()
        || hint.kitty_window_id.is_some()
    {
        let pids = macos_pids(hint.pid).await;
        if app.contains("wezterm") || hint.wezterm_pane.is_some() {
            // window_id used to carry a pane ID on macOS; retain that fallback.
            if let Some(id) = hint.window_id.as_deref().filter(|id| decimal_id(id)) {
                if command_ok("wezterm", &["cli", "activate-pane", "--pane-id", id]).await {
                    return activate_macos_app("com.github.wez.wezterm").await;
                }
            }
            if let Some(panes) = command_output("wezterm", &["cli", "list", "--format", "json"])
                .await
                .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            {
                if let Some((_, id)) = panes.as_array().and_then(|panes| {
                    panes
                        .iter()
                        .filter_map(|pane| {
                            let id = pane.get("pane_id")?.as_u64()?;
                            pane_rank(pane, id, hint.wezterm_pane.as_deref(), hint, title, &pids)
                                .map(|rank| (rank, id))
                        })
                        .min_by_key(|(rank, _)| *rank)
                }) {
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
        if app.contains("kitty") || hint.kitty_window_id.is_some() {
            if let Some(id) = hint.window_id.as_deref().filter(|id| decimal_id(id)) {
                if command_ok(
                    "kitty",
                    &["@", "focus-window", "--match", &format!("id:{id}")],
                )
                .await
                {
                    return activate_macos_app("net.kovidgoyal.kitty").await;
                }
            }
            if let Some(windows) = command_output("kitty", &["@", "ls"])
                .await
                .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            {
                let mut best = None;
                for window in windows.as_array().into_iter().flatten() {
                    for tab in window
                        .get("tabs")
                        .and_then(|v| v.as_array())
                        .into_iter()
                        .flatten()
                    {
                        for pane in tab
                            .get("windows")
                            .and_then(|v| v.as_array())
                            .into_iter()
                            .flatten()
                        {
                            if let Some(id) = pane.get("id").and_then(|v| v.as_u64()) {
                                if let Some(rank) = pane_rank(
                                    pane,
                                    id,
                                    hint.kitty_window_id.as_deref(),
                                    hint,
                                    title,
                                    &pids,
                                ) {
                                    if best.is_none_or(|(r, _)| rank < r) {
                                        best = Some((rank, id));
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some((_, id)) = best {
                    if command_ok(
                        "kitty",
                        &["@", "focus-window", "--match", &format!("id:{id}")],
                    )
                    .await
                    {
                        return activate_macos_app("net.kovidgoyal.kitty").await;
                    }
                }
            }
            for pid in pids {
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
    }
    let tty = hint.tty.as_deref().unwrap_or("");
    let session = hint
        .iterm_session_id
        .as_deref()
        .unwrap_or("")
        .rsplit(':')
        .next()
        .unwrap_or("");
    if (app.contains("iterm") || !session.is_empty() || (app.is_empty() && !tty.is_empty()))
        && applescript(ITERM_FOCUS_SCRIPT, &[session, tty, title]).await
    {
        return true;
    }
    if (app == "terminal"
        || app == "apple_terminal"
        || app == "terminal.app"
        || (app.is_empty() && !tty.is_empty()))
        && applescript(TERMINAL_FOCUS_SCRIPT, &[tty, title]).await
    {
        return true;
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
    let bundle = if app.contains("wezterm") || hint.wezterm_pane.is_some() {
        "com.github.wez.wezterm"
    } else if app.contains("kitty") || hint.kitty_window_id.is_some() {
        "net.kovidgoyal.kitty"
    } else if app.contains("ghostty") {
        "com.mitchellh.ghostty"
    } else if app.contains("iterm") || !session.is_empty() {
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
    if !app.is_empty()
        && applescript(
            "on run argv\ntell application (item 1 of argv) to activate\nend run",
            &[hint.app.as_deref().unwrap_or("")],
        )
        .await
    {
        return true;
    }
    let pids = macos_pids(hint.pid)
        .await
        .into_iter()
        .map(|p| p.to_string())
        .collect::<Vec<_>>();
    applescript(
        r#"on run argv
        tell application "System Events"
            repeat with targetPid in argv
                set matches to application processes whose unix id is (targetPid as integer)
                if (count of matches) > 0 then
                    set frontmost of item 1 of matches to true
                    return
                end if
            end repeat
        end tell
        error "No matching application process" number 1
    end run"#,
        &pids.iter().map(String::as_str).collect::<Vec<_>>(),
    )
    .await
}

#[cfg(target_os = "macos")]
async fn macos_pids(pid: Option<u32>) -> Vec<u32> {
    if pid.is_none() {
        return Vec::new();
    }
    let parents = command_output("ps", &["-axo", "pid=,ppid="])
        .await
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            Some((fields.next()?.parse().ok()?, fields.next()?.parse().ok()?))
        })
        .collect::<Vec<_>>();
    parent_chain(pid, &parents)
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn parent_chain(pid: Option<u32>, parents: &[(u32, u32)]) -> Vec<u32> {
    let mut pids = Vec::with_capacity(16);
    let mut next = pid.unwrap_or(0);
    while next > 1 && pids.len() < 16 && !pids.contains(&next) {
        pids.push(next);
        next = parents
            .iter()
            .find(|(pid, _)| *pid == next)
            .map_or(0, |(_, parent)| *parent);
    }
    pids
}

#[cfg(target_os = "macos")]
fn pane_rank(
    pane: &serde_json::Value,
    id: u64,
    wanted: Option<&str>,
    hint: &TerminalHint,
    title: &str,
    pids: &[u32],
) -> Option<usize> {
    if wanted.and_then(|s| s.parse::<u64>().ok()) == Some(id) {
        return Some(0);
    }
    let pid_rank = |pid: u64| {
        u32::try_from(pid)
            .ok()
            .and_then(|pid| pids.iter().position(|p| *p == pid))
            .map(|r| r + 1)
    };
    let processes = pane.get("foreground_processes").and_then(|v| v.as_array());
    if let Some(rank) = pane
        .get("pid")
        .and_then(|v| v.as_u64())
        .and_then(pid_rank)
        .into_iter()
        .chain(
            processes
                .into_iter()
                .flatten()
                .filter_map(|p| p.get("pid").and_then(|v| v.as_u64()).and_then(pid_rank)),
        )
        .min()
    {
        return Some(rank);
    }
    let cwd_matches = |value: &serde_json::Value| {
        hint.cwd
            .as_deref()
            .filter(|s| !s.is_empty())
            .is_some_and(|cwd| {
                value.get("cwd").and_then(|v| v.as_str()).is_some_and(|s| {
                    percent_encoding::percent_decode_str(s)
                        .decode_utf8_lossy()
                        .trim_end_matches('/')
                        .ends_with(cwd.trim_end_matches('/'))
                })
            })
    };
    if cwd_matches(pane) || processes.into_iter().flatten().any(cwd_matches) {
        return Some(20);
    }
    pane.get("title")
        .and_then(|v| v.as_str())
        .is_some_and(|s| contains_text(s, title))
        .then_some(21)
}

#[cfg(target_os = "macos")]
async fn applescript(script: &str, values: &[&str]) -> bool {
    let mut args = vec!["-e", script, "--"];
    args.extend_from_slice(values);
    command_ok("osascript", &args).await
}

#[cfg(target_os = "macos")]
async fn activate_macos_app(bundle: &str) -> bool {
    applescript(
        "on run argv\ntell application id (item 1 of argv) to activate\nend run",
        &[bundle],
    )
    .await
}

#[cfg(target_os = "macos")]
const ITERM_FOCUS_SCRIPT: &str = r#"on run argv
    set targetSession to item 1 of argv
    set targetTty to item 2 of argv
    set targetTitle to item 3 of argv
    if application "iTerm2" is not running then error "iTerm2 is not running" number 1
    tell application "iTerm2"
        set bestRank to 99
        repeat with w in windows
            repeat with t in tabs of w
                repeat with s in sessions of t
                    set matchRank to 99
                    try
                        if targetSession is not "" and (unique ID of s contains targetSession) then set matchRank to 0
                    end try
                    try
                        if matchRank > 1 and targetTty is not "" and (tty of s is targetTty) then set matchRank to 1
                    end try
                    try
                        if matchRank > 2 and targetTitle is not "" and (name of s contains targetTitle) then set matchRank to 2
                    end try
                    if matchRank < bestRank then
                        set bestRank to matchRank
                        set bestWindow to contents of w
                        set bestTab to contents of t
                        set bestSession to contents of s
                    end if
                end repeat
            end repeat
        end repeat
        if bestRank is 99 then error "No matching iTerm2 session" number 1
        tell bestTab to select
        tell bestSession to select
        set index of bestWindow to 1
        activate
    end tell
end run"#;

#[cfg(target_os = "macos")]
const TERMINAL_FOCUS_SCRIPT: &str = r#"on run argv
    set targetTty to item 1 of argv
    set targetTitle to item 2 of argv
    if application "Terminal" is not running then error "Terminal is not running" number 1
    tell application "Terminal"
        set bestRank to 99
        repeat with w in windows
            repeat with t in tabs of w
                set matchRank to 99
                try
                    if targetTty is not "" and (tty of t is targetTty) then set matchRank to 0
                end try
                try
                    if matchRank > 1 and targetTitle is not "" and ((custom title of t contains targetTitle) or (name of t contains targetTitle)) then set matchRank to 1
                end try
                if matchRank < bestRank then
                    set bestRank to matchRank
                    set bestWindow to contents of w
                    set bestTab to contents of t
                end if
            end repeat
        end repeat
        if bestRank is 99 then error "No matching Terminal tab" number 1
        set selected of bestTab to true
        try
            set frontmost of bestWindow to true
        end try
        set index of bestWindow to 1
        activate
    end tell
end run"#;

#[cfg(target_os = "windows")]
async fn platform_focus(hint: &TerminalHint, title: &str) -> bool {
    win32::focus(hint, title)
}

#[cfg(target_os = "windows")]
mod win32 {
    use super::{match_rank, parent_chain, TerminalHint};
    use std::{ffi::c_void, mem, ptr};

    type Handle = *mut c_void;
    #[repr(C)]
    struct ProcessEntry {
        size: u32,
        _usage: u32,
        pid: u32,
        _heap: usize, // ULONG_PTR, not DWORD; inserts 4 bytes of padding on Win64.
        _module: u32,
        _threads: u32,
        parent: u32,
        _priority: i32,
        _flags: u32,
        _exe: [u16; 260],
    }
    #[cfg(target_pointer_width = "64")]
    const _: () = {
        assert!(mem::size_of::<ProcessEntry>() == 568);
        assert!(mem::align_of::<ProcessEntry>() == 8);
        assert!(mem::offset_of!(ProcessEntry, _heap) == 16);
        assert!(mem::offset_of!(ProcessEntry, parent) == 32);
        assert!(mem::offset_of!(ProcessEntry, _exe) == 44);
    };
    #[cfg(target_pointer_width = "32")]
    const _: () = {
        assert!(mem::size_of::<ProcessEntry>() == 556);
        assert!(mem::align_of::<ProcessEntry>() == 4);
        assert!(mem::offset_of!(ProcessEntry, parent) == 24);
        assert!(mem::offset_of!(ProcessEntry, _exe) == 36);
    };

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> Handle;
        fn Process32FirstW(snapshot: Handle, entry: *mut ProcessEntry) -> i32;
        fn Process32NextW(snapshot: Handle, entry: *mut ProcessEntry) -> i32;
        fn CloseHandle(handle: Handle) -> i32;
        fn GetCurrentThreadId() -> u32;
    }
    #[link(name = "user32")]
    extern "system" {
        fn EnumWindows(
            callback: unsafe extern "system" fn(Handle, isize) -> i32,
            data: isize,
        ) -> i32;
        fn IsWindowVisible(hwnd: Handle) -> i32;
        fn GetWindowThreadProcessId(hwnd: Handle, pid: *mut u32) -> u32;
        fn GetWindowTextW(hwnd: Handle, text: *mut u16, count: i32) -> i32;
        fn GetClassNameW(hwnd: Handle, text: *mut u16, count: i32) -> i32;
        fn IsIconic(hwnd: Handle) -> i32;
        fn ShowWindow(hwnd: Handle, command: i32) -> i32;
        fn GetForegroundWindow() -> Handle;
        fn AttachThreadInput(from: u32, to: u32, attach: i32) -> i32;
        fn BringWindowToTop(hwnd: Handle) -> i32;
        fn SetForegroundWindow(hwnd: Handle) -> i32;
    }

    fn pids(pid: Option<u32>) -> Vec<u32> {
        if pid.is_none_or(|p| p <= 1) {
            return Vec::new();
        }
        let mut parents = Vec::new();
        // SAFETY: snapshot flags are TH32CS_SNAPPROCESS; no pointers passed to creation.
        let snapshot = unsafe { CreateToolhelp32Snapshot(0x00000002, 0) };
        if !snapshot.is_null() && snapshot != (-1isize as Handle) {
            // SAFETY: every ProcessEntry field admits zero; repr(C) layout is asserted above.
            let mut entry: ProcessEntry = unsafe { mem::zeroed() };
            entry.size = mem::size_of::<ProcessEntry>() as u32;
            // SAFETY: snapshot is valid and entry is writable, correctly sized/aligned.
            unsafe {
                let mut present = Process32FirstW(snapshot, &mut entry);
                while present != 0 {
                    parents.push((entry.pid, entry.parent));
                    present = Process32NextW(snapshot, &mut entry);
                }
                CloseHandle(snapshot); // Only the snapshot is owned; HWNDs are borrowed.
            }
        }
        parent_chain(pid, &parents)
    }

    struct Search<'a> {
        hint: &'a TerminalHint,
        title: &'a str,
        pids: Vec<u32>,
        best: Handle,
        rank: usize,
    }

    unsafe extern "system" fn visit(hwnd: Handle, data: isize) -> i32 {
        // SAFETY: EnumWindows invokes synchronously; data points to our live, exclusive Search.
        let search = unsafe { &mut *(data as *mut Search<'_>) };
        // SAFETY: HWND comes from EnumWindows; the API handles concurrently destroyed windows.
        if unsafe { IsWindowVisible(hwnd) } == 0 {
            return 1;
        }
        let mut pid = 0;
        let mut text = [0u16; 1024];
        let mut class = [0u16; 256];
        // SAFETY: all output buffers/pid pointers are valid; counts match their capacities.
        let (text_len, class_len) = unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
            (
                GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32),
                GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32),
            )
        };
        let text = String::from_utf16_lossy(&text[..text_len.clamp(0, text.len() as i32) as usize]);
        let class =
            String::from_utf16_lossy(&class[..class_len.clamp(0, class.len() as i32) as usize]);
        let rank = match_rank(
            search.hint,
            search.title,
            &search.pids,
            Some(&(hwnd as usize).to_string()),
            Some(pid as u64),
            Some(&class),
            Some(&text),
        )
        .or_else(|| {
            if search
                .hint
                .app
                .as_deref()
                .is_some_and(|app| app.eq_ignore_ascii_case("vscode"))
                && super::contains_text(&text, "Visual Studio Code")
            {
                Some(22)
            } else if class == "CASCADIA_HOSTING_WINDOW_CLASS" || class == "WindowsTerminal" {
                Some(23)
            } else {
                None
            }
        });
        if let Some(rank) = rank.filter(|rank| *rank < search.rank) {
            search.rank = rank;
            search.best = hwnd;
        }
        1
    }

    pub(super) fn focus(hint: &TerminalHint, title: &str) -> bool {
        let mut search = Search {
            hint,
            title,
            pids: pids(hint.pid),
            best: ptr::null_mut(),
            rank: usize::MAX,
        };
        // SAFETY: search lives until synchronous enumeration returns; callback never retains it.
        if unsafe { EnumWindows(visit, &mut search as *mut Search<'_> as isize) } == 0
            || search.best.is_null()
        {
            return false;
        }
        // SAFETY: Win32 validates borrowed HWNDs. Attach only distinct valid threads, and detach
        // only if attachment succeeded. No early return can bypass detachment.
        unsafe {
            let hwnd = search.best;
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, 9);
            } // SW_RESTORE
            let current = GetCurrentThreadId();
            let foreground = GetWindowThreadProcessId(GetForegroundWindow(), ptr::null_mut());
            let attached = foreground != 0
                && foreground != current
                && AttachThreadInput(current, foreground, 1) != 0;
            BringWindowToTop(hwnd);
            let focused = SetForegroundWindow(hwnd) != 0 || GetForegroundWindow() == hwnd;
            if attached {
                AttachThreadInput(current, foreground, 0);
            }
            focused
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
async fn platform_focus(_hint: &TerminalHint, _title: &str) -> bool {
    false
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn window_ranking_is_specific_and_never_matches_empty_titles() {
        let hint = TerminalHint {
            window_id: Some("0x2a".into()),
            app: Some("kitty".into()),
            ..Default::default()
        };
        assert_eq!(
            match_rank(
                &hint,
                "repo",
                &[7, 8],
                Some("42"),
                Some(8),
                Some("kitty"),
                Some("repo")
            ),
            Some(0)
        );
        assert_eq!(
            match_rank(
                &hint,
                "repo",
                &[7, 8],
                None,
                Some(8),
                Some("kitty"),
                Some("repo")
            ),
            Some(2)
        );
        assert_eq!(
            match_rank(&hint, "repo", &[], None, None, Some("kitty"), Some("REPO")),
            Some(21)
        );
        assert_eq!(
            match_rank(
                &TerminalHint::default(),
                "",
                &[],
                None,
                None,
                None,
                Some("any")
            ),
            None
        );
    }

    #[test]
    fn gnome_tuple_decodes_quotes_and_backslashes() {
        let windows = gdbus_json(r#"('[{"id":7,"title":"Bob\'s C:\\\\work"}]',)"#).unwrap();
        assert_eq!(windows[0]["title"], r#"Bob's C:\work"#);
        let windows = gdbus_json(r#"("[{\"id\":8,\"title\":\"a\\\\b\"}]",)"#).unwrap();
        assert_eq!(windows[0]["title"], r#"a\b"#);
        assert!(gdbus_json("('unterminated").is_none());
        assert!(kde_window_id("{12345678-1234-5678-abcd-123456789abc}"));
        assert!(!kde_window_id("--unexpected-option"));
    }
}
