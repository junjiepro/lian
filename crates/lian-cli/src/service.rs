//! Per-user native service lifecycle. No elevated helper or background polling.
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result};
use lian_core::{data_dir, DaemonInfo, HealthResponse};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct ServiceStatus {
    pub installed: bool,
    pub service_manager: &'static str,
    pub unit_path: Option<PathBuf>,
    pub service_active: bool,
    pub daemon_running: bool,
    pub pid: Option<u32>,
    pub version: Option<String>,
    pub health_ok: bool,
    pub fallback_reason: Option<String>,
    pub linger: Option<bool>,
    pub note: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ServiceReport {
    pub ok: bool,
    pub action: &'static str,
    #[serde(flatten)]
    pub status: ServiceStatus,
    pub systemd_active: bool,
    pub fallback: bool,
    pub note: Option<String>,
}

fn local_url() -> String {
    super::resolve_base_url(None)
}

pub fn is_installed() -> bool {
    platform::installed()
}

pub async fn status(base_url: &str) -> Result<ServiceStatus> {
    let info = super::load_daemon_info().filter(|info| matches_url(base_url, info));
    let client = super::api_client(500)?;
    let health = match client.get(format!("{base_url}/v1/health")).send().await {
        Ok(response) if response.status().is_success() => {
            response.json::<HealthResponse>().await.ok()
        }
        _ => None,
    };
    let health_ok = health.as_ref().is_some_and(|health| {
        health.ok
            && info
                .as_ref()
                .is_none_or(|info| info.node_id == health.node.node_id)
    });
    let live_info = info.filter(|info| health_ok || super::upgrade::pid_alive(info.pid));
    let installed = is_installed();
    let fallback_reason = unavailable_reason();
    let (linger, note) = linger_diagnostics().await;
    Ok(ServiceStatus {
        installed,
        service_manager: platform::NAME,
        unit_path: platform::unit_path().ok().flatten(),
        service_active: installed && fallback_reason.is_none() && platform::active(),
        daemon_running: health_ok || live_info.is_some(),
        pid: live_info.as_ref().map(|info| info.pid),
        version: live_info.map(|info| info.version),
        health_ok,
        fallback_reason,
        linger,
        note,
    })
}

fn unavailable_reason() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        platform::availability().err()
    }
    #[cfg(not(target_os = "linux"))]
    {
        // Do not add another PowerShell/launchctl availability probe to status.
        // Lifecycle operations already decide whether a native fallback is needed.
        None
    }
}

async fn linger_diagnostics() -> (Option<bool>, Option<String>) {
    #[cfg(target_os = "linux")]
    {
        let Some(user) = std::env::var("USER")
            .ok()
            .filter(|user| !user.trim().is_empty())
        else {
            return (None, None);
        };
        // Best-effort and asynchronous: an absent/hung login manager must not hold
        // up CLI lifecycle commands or leave a loginctl subprocess behind.
        let mut command = tokio::process::Command::new("loginctl");
        command
            .args(["show-user", &user, "-p", "Linger", "--value"])
            .stdin(Stdio::null())
            .kill_on_drop(true);
        let linger = match tokio::time::timeout(Duration::from_millis(500), command.output()).await
        {
            Ok(Ok(output)) if output.status.success() => {
                match String::from_utf8_lossy(&output.stdout).trim() {
                    "yes" => Some(true),
                    "no" => Some(false),
                    _ => None,
                }
            }
            _ => None,
        };
        let over_ssh = ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
            .iter()
            .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()));
        let note = (over_ssh && linger != Some(true)).then(|| format!(
            "SSH session: systemd user linger is {}. Run `loginctl enable-linger {user}` to keep liand running after logout (authorization may be required).",
            if linger == Some(false) { "disabled" } else { "unknown (loginctl unavailable)" }));
        return (linger, note);
    }
    #[cfg(not(target_os = "linux"))]
    {
        (None, None)
    }
}

async fn report(action: &'static str, base_url: &str, fallback: bool) -> Result<ServiceReport> {
    let status = status(base_url).await?;
    let mut notes = Vec::new();
    if fallback {
        notes.push(format!("{}: {}. Start/stop use direct daemon startup / HTTP shutdown instead; service configuration is {}.",
            platform::NAME, status.fallback_reason.as_deref().unwrap_or("native service unavailable"),
            if action == "uninstall" { "removed" } else { "retained" }));
    }
    if let Some(note) = &status.note {
        notes.push(note.clone());
    }
    Ok(ServiceReport {
        ok: true,
        action,
        systemd_active: cfg!(target_os = "linux") && status.fallback_reason.is_none(),
        status,
        fallback,
        note: (!notes.is_empty()).then(|| notes.join(" ")),
    })
}

pub async fn install(liand_bin: &Path, dir: &Path, start_now: bool) -> Result<ServiceReport> {
    let binary = resolve_binary(liand_bin)?;
    let dir = std::path::absolute(dir)?;
    super::uninstall::service_scope(&binary, &dir)?;
    if platform::installed() {
        verify_product_service()?;
    }
    if let Some(path) = platform::unit_path()? {
        super::uninstall::check_service(&path)?;
    }
    platform::write_install(&binary, &dir)?;
    if let Some(path) = platform::unit_path()? {
        super::uninstall::record_service(&path, &binary, &dir)?;
    }
    #[cfg(windows)]
    platform::record_owner(&binary, &dir)?;
    let available = platform::available();
    if available {
        platform::prepare()?;
        // Stop an existing direct instance first, so the manager owns the new PID.
        if start_now {
            stop(&local_url()).await?;
        }
        platform::enable(start_now)?;
        if start_now {
            wait_ready().await?;
        }
    } else if start_now {
        super::daemon::start(&binary).await?;
    }
    if start_now {
        super::uninstall::remember_daemon(&binary)?;
    }
    report("install", &local_url(), !available).await
}

pub(crate) fn verify_product_service() -> Result<()> {
    if let Some(path) = platform::unit_path()? {
        super::uninstall::check_service(&path)?;
    }
    #[cfg(windows)]
    platform::verify_owner()?;
    Ok(())
}

pub(crate) fn verify_product_service_at(value: &serde_json::Value) -> Result<()> {
    if let Some(path) = platform::unit_path()? {
        super::uninstall::check_service_at(value, &path)?;
    }
    #[cfg(windows)]
    platform::verify_owner_at(value)?;
    Ok(())
}

pub(crate) async fn start_after_owned_upgrade(
    value: &mut serde_json::Value,
    binary: &Path,
) -> Result<()> {
    super::uninstall::restart_scope(value)?;
    super::uninstall::owned_file(value, binary)?;
    let managed = value.get("service").is_some();
    if managed {
        verify_product_service_at(value)?;
    }
    if managed && is_installed() && platform::available() {
        platform::start().context(super::daemon::UncertainStartup)?;
        wait_ready()
            .await
            .context(super::daemon::UncertainStartup)?;
    } else {
        super::daemon::spawn_and_wait(binary).await?;
    }
    super::uninstall::remember_scoped(value, binary).context(super::daemon::UncertainStartup)?;
    super::uninstall::verified_daemon(value).context(super::daemon::UncertainStartup)?;
    Ok(())
}

pub(crate) fn verify_inactive_product_service() -> Result<()> {
    verify_product_service()?;
    anyhow::ensure!(!platform::active(), "Owned service is active without a verified daemon identity; stop it explicitly before product removal");
    Ok(())
}

pub(crate) fn quiesce_product_service() -> Result<bool> {
    verify_product_service()?;
    let available = platform::available();
    if available {
        platform::stop()?;
    }
    Ok(available)
}

pub(crate) fn finish_product_service(available: bool, remove: bool) -> Result<()> {
    verify_product_service()?;
    if available {
        platform::finish_stop()?;
    }
    if remove {
        platform::remove_install(available)?;
    }
    Ok(())
}

pub(crate) fn remove_inactive_product_service() -> Result<()> {
    verify_inactive_product_service()?;
    platform::remove_install(platform::available())
}

pub async fn uninstall() -> Result<ServiceReport> {
    let installed = is_installed();
    let available = platform::available();
    if installed {
        verify_product_service()?;
        stop(&local_url()).await?;
    }
    platform::remove_install(available)?;
    report("uninstall", &local_url(), installed && !available).await
}

pub async fn start(liand_bin: &Path) -> Result<ServiceReport> {
    let installed = is_installed();
    let managed = installed && platform::available();
    if managed {
        verify_product_service()?;
        let before = status(&local_url()).await?;
        if before.daemon_running && !before.service_active {
            // A prior no-bus fallback may still be running directly. Transfer
            // ownership instead of launching a second daemon on its data dir.
            stop(&local_url()).await?;
        }
        platform::start()?;
        wait_ready().await?;
    } else {
        super::daemon::start(liand_bin).await?;
    }
    super::uninstall::remember_daemon(liand_bin)?;
    report("start", &local_url(), installed && !managed).await
}

pub async fn stop(base_url: &str) -> Result<ServiceReport> {
    let before = status(base_url).await?;
    let local = super::load_daemon_info()
        .filter(|info| super::is_loopback_url(base_url) && matches_url(base_url, info));
    let mut native = if let Some(info) = &local {
        if let Some(identity) = super::uninstall::identity(info.pid)? {
            let binary = super::find_sibling_bin("liand")
                .context("Use the CLI from the running daemon installation to verify shutdown")?;
            anyhow::ensure!(
                identity.0 == std::fs::canonicalize(binary)?,
                "Local daemon executable belongs to another installation; retain its state"
            );
            Some(super::process_guard::ExitWatch::capture(
                info.pid, &identity,
            )?)
        } else {
            anyhow::ensure!(
                !before.health_ok,
                "Healthy endpoint has no matching live local process identity; retain its state"
            );
            None
        }
    } else {
        None
    };
    let managed = before.installed && platform::available();
    // Bind exit proof BEFORE quiescing launches or requesting graceful shutdown.
    if managed {
        ensure_local_target(base_url)?;
        verify_product_service()?;
        platform::stop()?;
    }
    let client = super::api_client(1500)?;
    if before.daemon_running || native.is_some() {
        if let Some(info) = &local {
            if let Some(current) = super::load_daemon_info() {
                anyhow::ensure!(
                    current.pid == info.pid
                        && current.node_id == info.node_id
                        && current.token == info.token,
                    "Local daemon metadata changed before shutdown; retain its state"
                );
            }
        }
        let response = client
            .post(format!("{base_url}/v1/system/shutdown"))
            .send()
            .await;
        if let Ok(response) = response {
            anyhow::ensure!(
                response.status().is_success(),
                "Daemon shutdown failed (HTTP {}); binaries were not replaced",
                response.status()
            );
        }
        if let Some(native) = &mut native {
            super::upgrade::wait_for_daemon_shutdown(
                &client,
                base_url,
                native,
                Duration::from_secs(10),
                Duration::from_millis(100),
            )
            .await?;
        } else {
            // Remote shutdown is an authenticated HTTP action, never local PID authority.
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            loop {
                let gone = client
                    .get(format!("{base_url}/v1/health"))
                    .timeout(Duration::from_millis(250))
                    .send()
                    .await
                    .map(|response| !response.status().is_success())
                    .unwrap_or(true);
                if gone {
                    break;
                }
                anyhow::ensure!(
                    tokio::time::Instant::now() < deadline,
                    "Shutdown endpoint remained healthy within 10 seconds"
                );
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
    if managed {
        platform::finish_stop()?;
    }
    if let Some(info) = &local {
        anyhow::ensure!(
            super::load_daemon_info().is_none_or(|current| current.pid == info.pid),
            "Another daemon acquired the local data root; retain its state"
        );
    }
    let mut result = report("stop", base_url, before.installed && !managed).await?;
    if local.is_none() && before.daemon_running {
        result.note =
            Some("HTTP shutdown completed; remote process exit is not locally verified".into());
    }
    Ok(result)
}

pub async fn restart(liand_bin: &Path, base_url: &str) -> Result<ServiceReport> {
    let installed = is_installed();
    let managed = installed && platform::available();
    if managed {
        ensure_local_target(base_url)?;
        let old_pid = status(base_url).await?.pid;
        #[cfg(target_os = "windows")]
        {
            stop(base_url).await?;
            platform::start()?;
        }
        #[cfg(not(target_os = "windows"))]
        platform::restart()?;
        wait_ready_after(old_pid).await?;
    } else {
        stop(base_url).await?;
        super::daemon::start(liand_bin).await?;
    }
    report("restart", &local_url(), installed && !managed).await
}

pub(crate) fn matches_url(base_url: &str, info: &DaemonInfo) -> bool {
    let Ok(target) = reqwest::Url::parse(base_url) else {
        return false;
    };
    let Ok(local) = reqwest::Url::parse(&info.base_url()) else {
        return false;
    };
    target.origin() == local.origin()
        || (target.scheme() == local.scheme()
            && target.port_or_known_default() == local.port_or_known_default()
            && matches!(
                target.host_str(),
                Some("localhost" | "127.0.0.1" | "[::1]" | "::1")
            )
            && matches!(
                local.host_str(),
                Some("localhost" | "127.0.0.1" | "[::1]" | "::1")
            ))
}

fn ensure_local_target(base_url: &str) -> Result<()> {
    anyhow::ensure!(
        super::is_loopback_url(base_url),
        "Native service management requires a local daemon URL"
    );
    if let Some(info) = super::load_daemon_info() {
        anyhow::ensure!(matches_url(base_url, &info), "The selected URL is not the local service daemon; refusing to stop a different service");
    } else {
        let target = reqwest::Url::parse(base_url)?;
        anyhow::ensure!(
            matches!(
                target.host_str(),
                Some("localhost" | "127.0.0.1" | "[::1]" | "::1")
            ),
            "Native service management requires a local daemon URL"
        );
    }
    Ok(())
}

async fn wait_ready() -> Result<DaemonInfo> {
    wait_ready_after(None).await
}

async fn wait_ready_after(old_pid: Option<u32>) -> Result<DaemonInfo> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(info) = super::load_daemon_info() {
            if old_pid != Some(info.pid) && status(&info.base_url()).await?.health_ok {
                return Ok(info);
            }
        }
        anyhow::ensure!(
            tokio::time::Instant::now() < deadline,
            "Service daemon was not healthy within 10 seconds; inspect `lian daemon logs`"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

pub async fn logs(lines: usize, follow: bool) -> Result<()> {
    let path = data_dir().join("liand.log");
    #[cfg(target_os = "linux")]
    if is_installed() && platform::available() && (platform::active() || !path.is_file()) {
        // A previous direct-start log may still exist after moving to systemd.
        // The active unit writes to journald, so never follow that stale file.
        let mut command = Command::new("journalctl");
        command.args([
            "--user",
            "-u",
            "liand",
            "--no-pager",
            "-n",
            &lines.to_string(),
        ]);
        if follow {
            command.arg("-f");
        }
        let status = command
            .status()
            .context("Failed to read the service journal")?;
        anyhow::ensure!(status.success(), "journalctl failed ({status})");
        return Ok(());
    }
    anyhow::ensure!(
        path.is_file(),
        "No daemon log at {}; start liand first",
        path.display()
    );
    let mut file = std::fs::File::open(&path)?;
    // Seek backward in blocks instead of reading a potentially multi-GB log.
    let end = file.metadata()?.len();
    let mut start = end;
    let mut newlines = 0usize;
    let mut block = [0u8; 8192];
    while start > 0 && newlines <= lines && lines > 0 {
        let count = start.min(block.len() as u64) as usize;
        start -= count as u64;
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut block[..count])?;
        newlines += block[..count].iter().filter(|&&byte| byte == b'\n').count();
    }
    file.seek(SeekFrom::Start(start))?;
    let mut reader = BufReader::new(file.take(end - start));
    let mut last = VecDeque::new();
    let mut line = Vec::new();
    while reader.read_until(b'\n', &mut line)? > 0 {
        if lines > 0 {
            last.push_back(std::mem::take(&mut line));
            if last.len() > lines {
                last.pop_front();
            }
        }
        line.clear();
    }
    let mut stdout = std::io::stdout();
    for line in last {
        stdout.write_all(&line)?;
    }
    stdout.flush()?;
    if follow {
        let mut offset = end;
        loop {
            tokio::select! {
                result = tokio::signal::ctrl_c() => { result?; return Ok(()); }
                _ = tokio::time::sleep(Duration::from_millis(250)) => {}
            }
            // Reopen on each tick to follow rotations as well as appended bytes.
            let Ok(mut file) = std::fs::File::open(&path) else {
                continue;
            };
            let len = file.metadata()?.len();
            if len < offset {
                offset = 0;
            }
            file.seek(SeekFrom::Start(offset))?;
            offset += std::io::copy(&mut file, &mut stdout)?;
            stdout.flush()?;
        }
    }
    Ok(())
}

fn resolve_binary(binary: &Path) -> Result<PathBuf> {
    if binary.is_file() {
        return Ok(std::fs::canonicalize(binary)?);
    }
    if binary.components().count() == 1 {
        for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
            let candidate = dir.join(binary);
            #[cfg(windows)]
            let candidate = if candidate.extension().is_none() {
                candidate.with_extension("exe")
            } else {
                candidate
            };
            if candidate.is_file() {
                return Ok(std::fs::canonicalize(candidate)?);
            }
        }
    }
    anyhow::bail!("Daemon binary not found: {}", binary.display())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn home() -> Result<PathBuf> {
    #[cfg(unix)]
    if let Some(home) = std::env::var_os("HOME").filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(home));
    }
    dirs::home_dir().context("Cannot determine the user home directory")
}

fn path_text(path: &Path) -> Result<&str> {
    let text = path.to_str().context("Service paths must be valid UTF-8")?;
    anyhow::ensure!(
        !text.chars().any(char::is_control),
        "Service paths must not contain control characters"
    );
    Ok(text)
}

fn run(command: &mut Command) -> Result<std::process::Output> {
    command
        .stdin(Stdio::null())
        .output()
        .context("Failed to execute native service manager")
}

fn checked(command: &mut Command) -> Result<std::process::Output> {
    let output = run(command)?;
    anyhow::ensure!(
        output.status.success(),
        "Service manager failed ({}): {}{}",
        output.status,
        String::from_utf8_lossy(&output.stdout).trim(),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output)
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    pub const NAME: &str = "systemd --user";
    pub fn unit_path() -> Result<Option<PathBuf>> {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or(home()?.join(".config"));
        Ok(Some(config.join("systemd/user/liand.service")))
    }
    pub fn installed() -> bool {
        unit_path()
            .ok()
            .flatten()
            .is_some_and(|path| path.is_file())
    }
    fn systemctl(args: &[&str]) -> Command {
        let mut command = Command::new("systemctl");
        command.arg("--user").args(args);
        command
    }
    pub fn availability() -> std::result::Result<(), String> {
        let environment = run(&mut systemctl(&["show-environment"]))
            .map_err(|error| format!("systemd user bus probe failed: {error}"))?;
        if !environment.status.success() {
            let detail = String::from_utf8_lossy(&environment.stderr)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            return Err(format!(
                "systemd user bus is unreachable{}",
                if detail.is_empty() {
                    String::new()
                } else {
                    format!(": {detail}")
                }
            ));
        }
        // A user manager inherits XDG_CONFIG_HOME at login, not from this CLI.
        let unit = unit_path()
            .map_err(|error| format!("Cannot resolve user unit path: {error}"))?
            .ok_or_else(|| "No systemd user unit path for this configuration".to_owned())?;
        let parent = unit
            .parent()
            .and_then(Path::to_str)
            .ok_or_else(|| "Invalid systemd user unit path".to_owned())?;
        let paths = run(&mut systemctl(&["show", "--property=UnitPath", "--value"]))
            .map_err(|error| format!("Cannot query systemd user unit search path: {error}"))?;
        if !paths.status.success() {
            return Err("Cannot query systemd user unit search path".to_owned());
        }
        if !format!(" {} ", String::from_utf8_lossy(&paths.stdout).trim())
            .contains(&format!(" {parent} "))
        {
            return Err(format!("Custom configuration/unit directory {parent} is outside the systemd user unit search path (XDG_CONFIG_HOME is inherited at login)"));
        }
        Ok(())
    }
    pub fn available() -> bool {
        availability().is_ok()
    }
    pub fn active() -> bool {
        available()
            && run(&mut systemctl(&["is-active", "liand.service"]))
                .is_ok_and(|out| out.status.success())
    }
    pub(super) fn quote(value: &str, exec: bool) -> String {
        let escaped = value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%");
        format!(
            "\"{}\"",
            if exec {
                escaped.replace('$', "$$")
            } else {
                escaped
            }
        )
    }
    pub fn write_install(binary: &Path, dir: &Path) -> Result<()> {
        let path = unit_path()?.context("Missing systemd unit path")?;
        std::fs::create_dir_all(path.parent().unwrap())?;
        let mut environment = format!(
            "Environment={}\n",
            quote(&format!("LIAN_DATA_DIR={}", path_text(dir)?), false)
        );
        for name in [
            "LIAN_HOST",
            "LIAN_PORT",
            "LIAN_BUILTIN_SPACES_DIR",
            "LIAN_BUILTIN_PLUGINS_DIR",
        ] {
            if let Ok(value) = std::env::var(name) {
                anyhow::ensure!(!value.chars().any(char::is_control), "Invalid {name}");
                environment.push_str(&format!(
                    "Environment={}\n",
                    quote(&format!("{name}={value}"), false)
                ));
            }
        }
        std::fs::write(path, format!(
            "[Unit]\nDescription=Lian Task and Agent Status Daemon\nAfter=network.target\n\n[Service]\nType=simple\nExecStart={}\n{environment}Restart=on-failure\nRestartSec=2\nTimeoutStopSec=10\n\n[Install]\nWantedBy=default.target\n", quote(path_text(binary)?, true)))?;
        Ok(())
    }
    pub fn prepare() -> Result<()> {
        checked(&mut systemctl(&["daemon-reload"]))?;
        Ok(())
    }
    pub fn enable(start_now: bool) -> Result<()> {
        let args = if start_now {
            vec!["enable", "--now", "liand.service"]
        } else {
            vec!["enable", "liand.service"]
        };
        checked(&mut systemctl(&args))?;
        Ok(())
    }
    pub fn start() -> Result<()> {
        checked(&mut systemctl(&["start", "liand.service"]))?;
        Ok(())
    }
    pub fn stop() -> Result<()> {
        checked(&mut systemctl(&["stop", "liand.service"]))?;
        Ok(())
    }
    pub fn finish_stop() -> Result<()> {
        Ok(())
    }
    pub fn restart() -> Result<()> {
        checked(&mut systemctl(&["restart", "liand.service"]))?;
        Ok(())
    }
    pub fn remove_install(available: bool) -> Result<()> {
        if installed() && available {
            checked(&mut systemctl(&["disable", "--now", "liand.service"]))?;
        }
        if let Some(path) = unit_path()? {
            if path.exists() {
                std::fs::remove_file(&path)?;
            }
            // Also clean a prior enable symlink when the user bus is absent.
            let link = path
                .parent()
                .unwrap()
                .join("default.target.wants/liand.service");
            if std::fs::symlink_metadata(&link).is_ok() {
                std::fs::remove_file(link)?;
            }
        }
        if available {
            checked(&mut systemctl(&["daemon-reload"]))?;
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    pub const NAME: &str = "launchd";
    const LABEL: &str = "dev.lian.liand";
    fn domain() -> String {
        format!("gui/{}", unsafe { libc::geteuid() })
    }
    fn target() -> String {
        format!("{}/{LABEL}", domain())
    }
    pub fn unit_path() -> Result<Option<PathBuf>> {
        Ok(Some(
            home()?.join("Library/LaunchAgents/dev.lian.liand.plist"),
        ))
    }
    pub fn installed() -> bool {
        unit_path()
            .ok()
            .flatten()
            .is_some_and(|path| path.is_file())
    }
    fn launchctl(args: &[&str]) -> Command {
        let mut command = Command::new("launchctl");
        command.args(args);
        command
    }
    pub fn available() -> bool {
        run(&mut launchctl(&["print", &domain()])).is_ok_and(|out| out.status.success())
    }
    fn loaded() -> bool {
        run(&mut launchctl(&["print", &target()])).is_ok_and(|out| out.status.success())
    }
    pub fn active() -> bool {
        run(&mut launchctl(&["print", &target()])).is_ok_and(|out| {
            out.status.success()
                && String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .any(|line| line.trim().starts_with("pid = "))
        })
    }
    fn xml(value: &str) -> String {
        value
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;")
    }
    pub fn write_install(binary: &Path, dir: &Path) -> Result<()> {
        let path = unit_path()?.context("Missing LaunchAgent path")?;
        std::fs::create_dir_all(path.parent().unwrap())?;
        let mut environment = format!(
            "<key>LIAN_DATA_DIR</key><string>{}</string>",
            xml(path_text(dir)?)
        );
        for name in [
            "LIAN_HOST",
            "LIAN_PORT",
            "LIAN_BUILTIN_SPACES_DIR",
            "LIAN_BUILTIN_PLUGINS_DIR",
        ] {
            if let Ok(value) = std::env::var(name) {
                anyhow::ensure!(!value.chars().any(char::is_control), "Invalid {name}");
                environment.push_str(&format!(
                    "<key>{name}</key><string>{}</string>",
                    xml(&value)
                ));
            }
        }
        let log = xml(path_text(&dir.join("liand.log"))?);
        std::fs::write(
            path,
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>{LABEL}</string>
<key>ProgramArguments</key><array><string>{}</string></array>
<key>EnvironmentVariables</key><dict>{environment}</dict>
<key>RunAtLoad</key><true/>
<key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
<key>ThrottleInterval</key><integer>2</integer>
<key>StandardOutPath</key><string>{log}</string>
<key>StandardErrorPath</key><string>{log}</string>
</dict></plist>
"#,
                xml(path_text(binary)?)
            ),
        )?;
        Ok(())
    }
    pub fn prepare() -> Result<()> {
        Ok(())
    }
    pub fn enable(start_now: bool) -> Result<()> {
        checked(&mut launchctl(&["enable", &target()]))?;
        if start_now {
            start()?;
        }
        Ok(())
    }
    pub fn start() -> Result<()> {
        checked(&mut launchctl(&["enable", &target()]))?;
        if !loaded() {
            checked(&mut launchctl(&[
                "bootstrap",
                &domain(),
                path_text(&unit_path()?.unwrap())?,
            ]))?;
        } else {
            checked(&mut launchctl(&["kickstart", &target()]))?;
        }
        Ok(())
    }
    pub fn stop() -> Result<()> {
        if loaded() {
            checked(&mut launchctl(&["bootout", &target()]))?;
        }
        Ok(())
    }
    pub fn finish_stop() -> Result<()> {
        Ok(())
    }
    pub fn restart() -> Result<()> {
        if loaded() {
            checked(&mut launchctl(&["kickstart", "-k", &target()]))?;
        } else {
            start()?;
        }
        Ok(())
    }
    pub fn remove_install(available: bool) -> Result<()> {
        if available {
            stop()?;
        }
        if let Some(path) = unit_path()? {
            if path.exists() {
                std::fs::remove_file(path)?;
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::*;
    use base64::Engine;
    use std::sync::OnceLock;
    pub const NAME: &str = "Windows Task Scheduler";
    pub fn unit_path() -> Result<Option<PathBuf>> {
        Ok(None)
    }
    fn task_name() -> Option<String> {
        static TASK: OnceLock<Option<String>> = OnceLock::new();
        TASK.get_or_init(|| {
            let out = run(Command::new("whoami.exe").args(["/user", "/fo", "csv", "/nh"])).ok()?;
            if !out.status.success() {
                return None;
            }
            // Output: "DOMAIN\User","S-1-5-21-..."
            let line = String::from_utf8_lossy(&out.stdout);
            let sid = line.trim().rsplit(',').next()?.trim().trim_matches('"');
            if sid.starts_with("S-") && sid.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                Some(format!("\\Lian-{sid}\\LianDaemon"))
            } else {
                None
            }
        })
        .clone()
    }
    fn powershell(script: &str) -> Command {
        let mut command = Command::new("powershell.exe");
        // Drop PowerShell 7 module paths inherited through an intermediate process;
        // Windows PowerShell 5.1 builds its own default when PSModulePath is absent.
        command.env_remove("PSModulePath");
        command.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!("$ErrorActionPreference='Stop'; [Console]::OutputEncoding=[Text.UTF8Encoding]::new($false); $taskPath='\\Lian-'+[Security.Principal.WindowsIdentity]::GetCurrent().User.Value+'\\'; {script}"),
        ]);
        command
    }
    fn quote(value: &str) -> String {
        format!("'{}'", value.replace('\'', "''"))
    }
    pub fn installed() -> bool {
        // Avoid spawning PowerShell + CIM ScheduledTasks (~2-4s) on every CLI daemon call.
        if let Some(tn) = task_name() {
            return run(Command::new("schtasks.exe").args(["/Query", "/TN", &tn]))
                .is_ok_and(|out| out.status.success());
        }
        run(&mut powershell(
            "Get-ScheduledTask -TaskPath $taskPath -TaskName 'LianDaemon' | Out-Null",
        ))
        .is_ok_and(|out| out.status.success())
    }
    pub fn available() -> bool {
        run(&mut powershell(
            "if ((Get-Service Schedule).Status -ne 'Running') { exit 1 }",
        ))
        .is_ok_and(|out| out.status.success())
    }
    pub fn active() -> bool {
        run(&mut powershell(
            "if ((Get-ScheduledTask -TaskPath $taskPath -TaskName 'LianDaemon').State -ne 'Running') { exit 1 }",
        ))
        .is_ok_and(|out| out.status.success())
    }
    fn check_legacy() -> Result<()> {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            let path = PathBuf::from(appdata)
                .join("Microsoft/Windows/Start Menu/Programs/Startup/LianDaemon.vbs");
            match std::fs::symlink_metadata(path) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Ok(_) => anyhow::bail!(
                    "Unowned legacy Startup entry requires inspection; it has not been removed"
                ),
                Err(_) => anyhow::bail!("Cannot safely inspect legacy Startup entry"),
            }
        }
        Ok(())
    }
    fn export_task_xml() -> Result<String> {
        // Export-ScheduledTask may omit the default-true <Enabled> element.
        // Normalize through the XML DOM so a missing element is created in the
        // task namespace instead of assigning a nonexistent PowerShell property.
        let output = checked(&mut powershell(
            r#"$owned=[xml](Export-ScheduledTask -TaskPath $taskPath -TaskName 'LianDaemon');
$task=$owned.DocumentElement;
if ($null -eq $task -or $task.LocalName -ne 'Task') { throw 'Unexpected scheduled task XML.' }
$settings=$null; foreach ($node in $task.ChildNodes) { if ($node.LocalName -eq 'Settings') { $settings=$node; break } }
if ($null -eq $settings) { throw 'Scheduled task XML is missing Settings.' }
$enabled=$null; foreach ($node in $settings.ChildNodes) { if ($node.LocalName -eq 'Enabled') { $enabled=$node; break } }
if ($null -eq $enabled) { $enabled=$owned.CreateElement($settings.Prefix, 'Enabled', $settings.NamespaceURI); $null=$settings.AppendChild($enabled) }
$enabled.InnerText='true';
$owned.OuterXml"#,
        ))?;
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }
    pub fn verify_owner() -> Result<()> {
        if installed() {
            let xml = export_task_xml()?;
            super::super::uninstall::check_windows_service(&xml)?;
        }
        Ok(())
    }
    pub fn verify_owner_at(value: &serde_json::Value) -> Result<()> {
        if installed() {
            let xml = export_task_xml()?;
            super::super::uninstall::check_windows_service_at(value, &xml)?;
        }
        Ok(())
    }
    pub fn record_owner(binary: &Path, dir: &Path) -> Result<()> {
        let xml = export_task_xml()?;
        super::super::uninstall::record_windows_service(&xml, binary, dir)
    }
    pub fn write_install(binary: &Path, dir: &Path) -> Result<()> {
        check_legacy()?;
        // The hidden PowerShell stays alive while liand runs, so the scheduler
        // tracks the daemon and can disable its logon trigger during upgrades.
        let mut script = format!("$env:LIAN_DATA_DIR={}; ", quote(path_text(dir)?));
        for name in [
            "LIAN_HOST",
            "LIAN_PORT",
            "LIAN_BUILTIN_SPACES_DIR",
            "LIAN_BUILTIN_PLUGINS_DIR",
        ] {
            if let Ok(value) = std::env::var(name) {
                anyhow::ensure!(!value.chars().any(char::is_control), "Invalid {name}");
                script.push_str(&format!("$env:{name}={}; ", quote(&value)));
            }
        }
        script.push_str(&format!(
            "$writer=[IO.StreamWriter]::new({},$true,[Text.UTF8Encoding]::new($false)); \
             $writer.AutoFlush=$true; try {{ & {} 2>&1 | ForEach-Object {{ $writer.WriteLine([string]$_) }}; \
             $code=$LASTEXITCODE }} finally {{ $writer.Dispose() }}; exit $code",
            quote(path_text(&dir.join("liand.log"))?),
            quote(path_text(binary)?)
        ));
        let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        // Register an action plus separate arguments, avoiding schtasks /TR's
        // short command-line limit for encoded paths. InteractiveToken + Limited
        // needs no credentials/elevation and is scoped to the installing user.
        let registration = format!(
            "$u=[Security.Principal.WindowsIdentity]::GetCurrent().Name; \
             $svc=New-Object -ComObject 'Schedule.Service'; $svc.Connect(); \
             try {{ $null=$svc.GetFolder($taskPath) }} catch {{ $null=$svc.GetFolder('\\').CreateFolder($taskPath.Trim('\\')) }}; \
             $a=New-ScheduledTaskAction -Execute 'powershell.exe' -Argument '-NoProfile -NonInteractive -WindowStyle Hidden -EncodedCommand {encoded}'; \
             $t=New-ScheduledTaskTrigger -AtLogOn -User $u; \
             $p=New-ScheduledTaskPrincipal -UserId $u -LogonType Interactive -RunLevel Limited; \
             $s=New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries; \
             Register-ScheduledTask -TaskPath $taskPath -TaskName 'LianDaemon' -Action $a -Trigger $t -Principal $p -Settings $s -Force | Out-Null"
        );
        checked(&mut powershell(&registration))?;
        Ok(())
    }
    pub fn prepare() -> Result<()> {
        Ok(())
    }
    pub fn enable(start_now: bool) -> Result<()> {
        checked(&mut powershell(
            "Enable-ScheduledTask -TaskPath $taskPath -TaskName 'LianDaemon' | Out-Null",
        ))?;
        if start_now {
            start()?;
        }
        Ok(())
    }
    pub fn start() -> Result<()> {
        checked(&mut powershell("Enable-ScheduledTask -TaskPath $taskPath -TaskName 'LianDaemon' | Out-Null; Start-ScheduledTask -TaskPath $taskPath -TaskName 'LianDaemon'"))?;
        Ok(())
    }
    pub fn stop() -> Result<()> {
        checked(&mut powershell(
            "Disable-ScheduledTask -TaskPath $taskPath -TaskName 'LianDaemon' | Out-Null",
        ))?;
        Ok(())
    }
    pub fn finish_stop() -> Result<()> {
        checked(&mut powershell(
            "Stop-ScheduledTask -TaskPath $taskPath -TaskName 'LianDaemon'",
        ))?;
        Ok(())
    }
    pub fn remove_install(_available: bool) -> Result<()> {
        if installed() {
            checked(&mut powershell("Unregister-ScheduledTask -TaskPath $taskPath -TaskName 'LianDaemon' -Confirm:$false; \
                $svc=New-Object -ComObject 'Schedule.Service'; $svc.Connect(); \
                if ($svc.GetFolder($taskPath).GetTasks(0).Count -eq 0) { $svc.GetFolder('\\').DeleteFolder($taskPath.Trim('\\'),0) }"))?;
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
compile_error!("Native daemon services support Linux, macOS and Windows");

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn systemd_paths_escape_specifiers_and_exec_expansion() {
        let value = "a\\b\"c%h$HOME";
        assert_eq!(
            super::platform::quote(value, true),
            "\"a\\\\b\\\"c%%h$$HOME\""
        );
        assert_eq!(
            super::platform::quote(value, false),
            "\"a\\\\b\\\"c%%h$HOME\""
        );
    }
}
