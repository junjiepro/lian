use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{bail, ensure, Context, Result};
use axum::{extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::api::Json;
use crate::collectors::home_dir;
use crate::secrets::write_secret_file;
use crate::state::AppState;

// Serializes this daemon's read/merge/write operations; never held on a Tokio worker.
static APPLY_GATE: Mutex<()> = Mutex::new(());
const CLAUDE_EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "PreCompact",
    "PostCompact",
    "PermissionRequest",
    "Notification",
    "Stop",
    "SessionEnd",
];

#[derive(Deserialize)]
pub struct ApplyRequest {
    #[serde(default)]
    configure_hooks: Vec<String>,
    #[serde(default)]
    dismiss_only: bool,
}

#[derive(Deserialize, Serialize)]
pub struct ApplyResponse {
    ok: bool,
    completed: bool,
    configured: Vec<String>,
    errors: Vec<String>,
    #[serde(default)]
    configured_count: usize,
    #[serde(default)]
    detected_count: usize,
}

#[derive(Deserialize)]
struct CodexHookConfig {
    #[serde(default)]
    notify: Option<toml::Spanned<Vec<String>>>,
}

pub async fn detect(State(state): State<Arc<AppState>>) -> (StatusCode, Json<Value>) {
    match tokio::task::spawn_blocking(move || detect_local(&state)).await {
        Ok(Ok(body)) => (StatusCode::OK, Json(body)),
        Ok(Err(error)) => server_error(error.to_string()),
        Err(error) => server_error(error.to_string()),
    }
}

fn detect_local(state: &AppState) -> Result<Value> {
    let completed = state
        .db
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_meta("onboarding_completed")?
        .as_deref()
        == Some("true");
    let home = home_dir();
    let claude = home.as_ref().map(|p| p.join(".claude/settings.json"));
    let codex = codex_home().map(|p| p.join("config.toml"));
    let claude_configured = claude
        .and_then(|p| read_optional(&p).ok())
        .flatten()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .is_some_and(|root| {
            CLAUDE_EVENTS.iter().all(|event| {
                root.get("hooks")
                    .and_then(|h| h.get(*event))
                    .and_then(Value::as_array)
                    .is_some_and(|entries| {
                        entries
                            .iter()
                            .filter_map(|e| e.get("hooks").and_then(Value::as_array))
                            .flatten()
                            .any(|h| {
                                h.get("command")
                                    .and_then(Value::as_str)
                                    .is_some_and(|command| {
                                        is_lian_claude_hook(command)
                                            && (command.ends_with(" --wait --timeout-secs 115")
                                                == (*event == "PermissionRequest"))
                                    })
                                    && h.get("async").and_then(Value::as_bool)
                                        == Some(*event != "PermissionRequest")
                                    && h.get("timeout").and_then(Value::as_u64)
                                        == Some(if *event == "PermissionRequest" {
                                            120
                                        } else {
                                            3
                                        })
                            })
                    })
            })
        });
    let codex_configured = codex
        .and_then(|p| read_optional(&p).ok())
        .flatten()
        .and_then(|raw| toml::from_str::<CodexHookConfig>(&raw).ok())
        .and_then(|root| root.notify)
        .is_some_and(|notify| is_lian_notify(notify.get_ref()));
    let specs = [
        ("claude-code", "Claude Code", "claude", ".claude"),
        ("codex", "Codex", "codex", ".codex"),
        ("opencode", "OpenCode", "opencode", ".local/share/opencode"),
        ("gemini", "Gemini CLI", "gemini", ".gemini"),
        ("cursor", "Cursor", "cursor", ".cursor"),
        ("aider", "Aider", "aider", ".aider"),
        ("orca", "Orca", "orca", ".orca"),
        ("docker", "Docker", "docker", ".docker"),
        ("git", "Git", "git", ".gitconfig"),
    ];
    let tools: Vec<Value> = specs.iter().map(|(id, name, command, relative)| {
        let env_dir = match *id { "codex" => "CODEX_HOME", "opencode" => "OPENCODE_DATA_DIR", "gemini" => "GEMINI_HOME", "cursor" => "CURSOR_DATA_DIR", "aider" => "AIDER_HOME", _ => "" };
        let detected = executable(command).is_some()
            || home.as_ref().is_some_and(|p| p.join(relative).exists())
            || std::env::var_os(env_dir).is_some_and(|p| !p.is_empty() && PathBuf::from(p).is_dir())
            || *id == "opencode" && home.as_ref().is_some_and(|p| p.join(".opencode").is_dir())
            || *id == "cursor" && (executable("cursor-agent").is_some() || crate::collectors::cursor::data_dirs().iter().any(|p| p.is_dir()));
        json!({"id": id, "name": name, "detected": detected,
            "hooks_configured": match *id { "claude-code" => claude_configured, "codex" => codex_configured, _ => false },
            "can_configure_hooks": matches!(*id, "claude-code" | "codex")})
    }).collect();
    Ok(json!({"completed": completed, "tools": tools}))
}

pub async fn apply(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ApplyRequest>,
) -> (StatusCode, Json<Value>) {
    match tokio::task::spawn_blocking(move || apply_local(&state, req)).await {
        Ok(Ok(body)) => (StatusCode::OK, Json(body)),
        Ok(Err(error)) => server_error(error.to_string()),
        Err(error) => server_error(error.to_string()),
    }
}

fn apply_local(state: &AppState, req: ApplyRequest) -> Result<Value> {
    let _gate = APPLY_GATE.lock().unwrap_or_else(|e| e.into_inner());
    let detected_count = detect_local(state)?["tools"].as_array().map_or(0, |tools| {
        tools.iter().filter(|tool| tool["detected"] == true).count()
    });
    let mut configured = Vec::new();
    let mut errors = Vec::new();
    let mut seen = HashSet::new();
    if !req.dismiss_only {
        for provider in req.configure_hooks {
            if !seen.insert(provider.clone()) {
                continue;
            }
            let result = match provider.as_str() {
                "claude-code" => configure_claude(),
                "codex" => configure_codex(),
                _ => Err(anyhow::anyhow!(
                    "hook configuration is supported only for claude-code and codex"
                )),
            };
            match result {
                Ok(()) => configured.push(provider),
                Err(error) => errors.push(format!("{provider}: {error}")),
            }
        }
    }
    let completed = req.dismiss_only || errors.is_empty();
    if completed {
        state
            .db
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_meta("onboarding_completed", "true")?;
    }
    Ok(serde_json::to_value(ApplyResponse {
        ok: completed,
        completed,
        configured_count: configured.len(),
        detected_count,
        configured,
        errors,
    })?)
}

fn configure_claude() -> Result<()> {
    let path = home_dir()
        .context("Home directory unavailable")?
        .join(".claude/settings.json");
    let previous = read_optional(&path)?;
    // Invalid settings are an error, not permission to replace the user's configuration.
    let mut root = match &previous {
        Some(raw) => serde_json::from_str::<Value>(raw).context("Invalid Claude settings JSON")?,
        None => json!({}),
    };
    let command = format!(
        "{}{} --data-dir {} hook claude-code",
        if cfg!(windows) { "& " } else { "" },
        quote(&lian_program()?),
        quote(&hook_data_dir()?)
    );
    merge_claude(&mut root, &command)?;
    let next = serde_json::to_string_pretty(&root)?;
    write_if_unchanged(&path, previous.as_deref(), &next)
}

fn merge_claude(root: &mut Value, command: &str) -> Result<()> {
    let hooks = root
        .as_object_mut()
        .context("Claude settings root must be an object")?
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("Claude hooks must be an object")?;
    for event in CLAUDE_EVENTS {
        let permission = *event == "PermissionRequest";
        let event_command = if permission {
            format!("{command} --wait --timeout-secs 115")
        } else {
            command.to_owned()
        };
        let timeout = if permission { 120 } else { 3 };
        let entries = hooks
            .entry(*event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .context("Claude hook event must be an array")?;
        let mut found = false;
        for entry in entries.iter_mut() {
            for hook in entry
                .get_mut("hooks")
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                if hook
                    .get("command")
                    .and_then(Value::as_str)
                    .is_some_and(is_lian_claude_hook)
                {
                    hook["command"] = json!(event_command);
                    hook["shell"] = json!(if cfg!(windows) { "powershell" } else { "bash" });
                    hook["timeout"] = json!(timeout);
                    hook["async"] = json!(!permission);
                    found = true;
                }
            }
        }
        if !found {
            entries.push(json!({"hooks": [{"type": "command", "command": event_command,
                "shell": if cfg!(windows) { "powershell" } else { "bash" }, "timeout": timeout, "async": !permission}]}));
        }
    }
    Ok(())
}

fn configure_codex() -> Result<()> {
    let path = codex_home()
        .context("Home directory unavailable")?
        .join("config.toml");
    let previous = read_optional(&path)?;
    let args = [
        lian_program()?,
        "--data-dir".into(),
        hook_data_dir()?,
        "hook".into(),
        "codex".into(),
    ];
    let next = merge_codex(previous.as_deref().unwrap_or(""), &args)?;
    write_if_unchanged(&path, previous.as_deref(), &next)
}

fn merge_codex(raw: &str, args: &[String]) -> Result<String> {
    let root = toml::from_str::<CodexHookConfig>(raw).context("Invalid Codex config TOML")?;
    if let Some(notify) = root.notify.as_ref() {
        ensure!(
            is_lian_notify(notify.get_ref()),
            "Codex already has another notify hook; leaving it unchanged"
        );
        if notify.get_ref() == args {
            return Ok(raw.into());
        }
        // Replace only the owned notify value, even in multiline TOML. Tables, keys and
        // surrounding comments remain byte-for-byte; use the current daemon's data directory.
        let mut next = raw.to_owned();
        next.replace_range(notify.span(), &serde_json::to_string(args)?);
        toml::from_str::<CodexHookConfig>(&next).context("Generated Codex config is invalid")?;
        return Ok(next);
    }
    // Prefix a root key: no fragile table-header search through multiline TOML strings.
    let next = format!("notify = {}\n{raw}", serde_json::to_string(args)?);
    toml::from_str::<CodexHookConfig>(&next).context("Generated Codex config is invalid")?;
    Ok(next)
}

fn codex_home() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|p| p.join(".codex")))
}

fn executable(command: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        #[cfg(windows)]
        let candidates = [
            dir.join(command),
            dir.join(format!("{command}.exe")),
            dir.join(format!("{command}.cmd")),
            dir.join(format!("{command}.bat")),
        ];
        #[cfg(not(windows))]
        let candidates = [dir.join(command)];
        for candidate in candidates {
            if let Ok(meta) = candidate.metadata() {
                if !meta.is_file() {
                    continue;
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if meta.permissions().mode() & 0o111 == 0 {
                        continue;
                    }
                }
                return Some(candidate);
            }
        }
    }
    None
}

fn lian_program() -> Result<String> {
    let name = if cfg!(windows) { "lian.exe" } else { "lian" };
    let sibling = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.join(name)))
        .filter(|p| p.is_file());
    let program = sibling
        .or_else(|| executable("lian"))
        .context("lian CLI not found beside liand or on PATH")?;
    Ok(std::path::absolute(program)?
        .to_str()
        .context("lian path is not UTF-8")?
        .into())
}

fn hook_data_dir() -> Result<String> {
    Ok(std::path::absolute(lian_core::data_dir())?
        .to_str()
        .context("Lian data directory is not UTF-8")?
        .into())
}

fn read_optional(path: &Path) -> Result<Option<String>> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                meta.is_file(),
                "Refusing to replace a symlink or non-file at {}",
                path.display()
            );
            ensure!(
                meta.len() <= 2 * 1024 * 1024,
                "Configuration file is too large"
            );
            Ok(Some(std::fs::read_to_string(path)?))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn write_if_unchanged(path: &Path, previous: Option<&str>, next: &str) -> Result<()> {
    if previous == Some(next) {
        return Ok(());
    }
    if read_optional(path)?.as_deref() != previous {
        bail!("Configuration changed during setup; retry without overwriting it");
    }
    write_secret_file(path, next.as_bytes())?;
    Ok(())
}

fn quote(value: &str) -> String {
    if cfg!(windows) {
        format!("'{}'", value.replace('\'', "''"))
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

fn literal(word: &str) -> Option<String> {
    if let Some(value) = word.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        let value = if cfg!(windows) {
            value.replace("''", "'")
        } else {
            value.replace("'\\''", "'")
        };
        return (quote(&value) == word).then_some(value);
    }
    if let Some(value) = word.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        return (!value.contains(['"', '$', '`'])).then(|| value.into());
    }
    (!word.is_empty()
        && !word.chars().any(char::is_whitespace)
        && !word.contains(['\'', '"', '$', '`', ';', '&', '|', '<', '>']))
    .then(|| word.into())
}

fn is_lian_claude_hook(command: &str) -> bool {
    let command = command
        .trim()
        .strip_suffix(" --wait --timeout-secs 115")
        .unwrap_or(command.trim());
    let Some(prefix) = command.strip_suffix(" hook claude-code") else {
        return false;
    };
    let prefix = prefix.strip_prefix("& ").unwrap_or(prefix);
    let program = literal(prefix).or_else(|| {
        prefix
            .match_indices(" --data-dir ")
            .find_map(|(offset, flag)| {
                literal(&prefix[offset + flag.len()..])?;
                literal(&prefix[..offset])
            })
    });
    program.is_some_and(|p| matches!(p.rsplit(['/', '\\']).next(), Some("lian" | "lian.exe")))
}

fn is_lian_notify(args: &[String]) -> bool {
    args.first()
        .is_some_and(|p| matches!(p.rsplit(['/', '\\']).next(), Some("lian" | "lian.exe")))
        && args.windows(2).any(|p| p == ["hook", "codex"])
}

fn server_error(error: String) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"ok": false, "error": error})),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hook_merges_preserve_user_configuration_and_are_idempotent() {
        let command = "'lian' --data-dir '/tmp/lian' hook claude-code";
        let mut root = json!({"model": "custom", "hooks": {
            "PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "audit"}]}],
            "PermissionRequest": [{"hooks": [{"type": "command", "command": command, "async": true, "timeout": 3}]}]
        }});
        merge_claude(&mut root, command).unwrap();
        let once = root.clone();
        merge_claude(&mut root, command).unwrap();
        assert_eq!(root, once);
        assert_eq!(root["model"], "custom");
        let permission = &root["hooks"]["PermissionRequest"][0]["hooks"][0];
        assert_eq!(
            permission["command"],
            format!("{command} --wait --timeout-secs 115")
        );
        assert_eq!(permission["async"], false);
        assert_eq!(permission["timeout"], 120);
        assert_eq!(root["hooks"]["PostCompact"][0]["hooks"][0]["async"], true);
        assert_eq!(root["hooks"]["PostCompact"][0]["hooks"][0]["timeout"], 3);
        assert_eq!(
            root["hooks"]["PreToolUse"][0]["hooks"][0]["command"],
            "audit"
        );
        let args = vec!["lian".into(), "hook".into(), "codex".into()];
        let raw = "# keep comments\nmodel = 'custom'\n[projects.test]\ntrust_level = 'trusted'\n";
        let next = merge_codex(raw, &args).unwrap();
        assert!(next.ends_with(raw));
        assert_eq!(merge_codex(&next, &args).unwrap(), next);
        let multiline = "# before\nnotify = [\n 'lian', '--data-dir', '/old',\n 'hook', 'codex'\n] # after\n[projects.test]\ntrust_level = 'trusted'\n";
        let updated = merge_codex(multiline, &args).unwrap();
        assert!(updated.starts_with("# before\nnotify = [\"lian\",\"hook\",\"codex\"] # after\n"));
        assert!(updated.ends_with("[projects.test]\ntrust_level = 'trusted'\n"));
        assert!(merge_codex("notify = ['another-hook']\n", &args).is_err());
        assert!(merge_codex("invalid = [", &args).is_err());
    }
}
