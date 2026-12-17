use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result};

/// Exchange the daemon credential for a short-lived, single-use browser URL.
/// Older/offline daemons fall back to the unauthenticated landing page, never a token URL.
pub async fn web_url(base_url: &str, token: Option<&str>) -> String {
    let fallback = format!("{}/", base_url.trim_end_matches('/'));
    let Some(token) = token.filter(|token| !token.trim().is_empty()) else {
        return fallback;
    };
    let Ok(mut url) = reqwest::Url::parse(&fallback) else {
        return fallback;
    };
    if url.scheme() != "http"
        || !matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
        || !url.username().is_empty()
        || base_url.contains('@')
    {
        return fallback;
    }
    let Ok(client) = reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(1500))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
    else {
        return fallback;
    };
    let response = client
        .post(url.join("v1/web/bootstrap").unwrap())
        .bearer_auth(token)
        .send()
        .await;
    if let Ok(response) = response {
        if response.status().is_success() {
            if let Ok(body) = response.json::<serde_json::Value>().await {
                if let Some(bootstrap) = body
                    .get("bootstrap_token")
                    .and_then(|v| v.as_str())
                    .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                {
                    url.set_path("/");
                    url.set_query(None);
                    url.set_fragment(None);
                    url.query_pairs_mut().append_pair("bootstrap", bootstrap);
                    return url.into();
                }
            }
        }
    }
    fallback
}

pub fn desktop_path() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("LIAN_UI_BIN").filter(|path| !path.is_empty()) {
        let path = PathBuf::from(path);
        anyhow::ensure!(
            path.is_file() || is_app(&path),
            "LIAN_UI_BIN does not point to a native app: {}",
            path.display()
        );
        return Ok(path);
    }
    let mut roots = vec![lian_core::data_dir().join("desktop")];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            roots.push(dir.join("desktop"));
        }
    }
    for root in roots {
        #[cfg(target_os = "windows")]
        let path = root.join("Lian").join("Lian.exe");
        #[cfg(target_os = "macos")]
        let path = root.join("Lian.app");
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        let path = root.join("Lian").join("Lian");
        if path.is_file() || is_app(&path) {
            return Ok(path);
        }
    }
    anyhow::bail!("Native Lian desktop app is not installed. Re-run the installer for a release with desktop/ bundled, or set LIAN_UI_BIN to your native app. Use `lian ui --web` explicitly for Local Web.");
}

fn is_app(path: &Path) -> bool {
    cfg!(target_os = "macos") && path.join("Contents/MacOS/Lian").is_file()
}

pub fn tui_path() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("LIAN_TUI_BIN").filter(|path| !path.is_empty()) {
        let path = PathBuf::from(path);
        anyhow::ensure!(
            path.is_file(),
            "LIAN_TUI_BIN does not point to a packaged TUI: {}",
            path.display()
        );
        return Ok(path);
    }
    let mut roots = vec![lian_core::data_dir().join("tui")];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            roots.push(dir.join("tui"));
        }
    }
    for root in roots {
        // Combined archives avoid the CLI basename; keep existing NSH packages usable.
        for name in if cfg!(windows) {
            ["lian-tui.exe", "lian.exe"]
        } else {
            ["lian-tui", "lian"]
        } {
            let path = root.join("Lian").join(name);
            if path.is_file() {
                return Ok(path);
            }
        }
    }
    anyhow::bail!("Packaged Lian TUI is not installed. The headless archive omits the TUI bundle. Install the combined Lian release with tui/ bundled, or set LIAN_TUI_BIN to a packaged TUI executable.");
}

pub fn launch_tui(path: &Path, base_url: &str, token: Option<&str>) -> Result<()> {
    let mut cmd = Command::new(path);
    cmd.env("LIAN_DAEMON_URL", base_url);
    if let Some(tok) = token.filter(|t| !t.trim().is_empty()) {
        cmd.env("LIAN_DAEMON_TOKEN", tok);
    }
    let status = cmd
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .with_context(|| format!("Failed to launch TUI {}", path.display()))?;
    anyhow::ensure!(
        status.success(),
        "Lian TUI exited unsuccessfully ({status})"
    );
    Ok(())
}

pub fn preflight_desktop() -> Result<()> {
    #[cfg(target_os = "linux")]
    anyhow::ensure!(
        ["DISPLAY", "WAYLAND_DISPLAY"].iter()
            .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty())),
        "No graphical session is available (DISPLAY and WAYLAND_DISPLAY are empty). Use `lian ui --tui` in this terminal, or `lian ui --web` for a browser."
    );
    Ok(())
}

pub fn launch(path: &Path, base_url: &str, token: Option<&str>) -> Result<()> {
    preflight_desktop()?;
    #[cfg(target_os = "macos")]
    if is_app(path) {
        let mut cmd = Command::new("open");
        cmd.arg("--env")
            .arg(format!("LIAN_DAEMON_URL={base_url}"))
            .arg(path);
        if let Some(tok) = token.filter(|t| !t.trim().is_empty()) {
            cmd.env("LIAN_DAEMON_TOKEN", tok);
        }
        let status = cmd.status()?;
        anyhow::ensure!(
            status.success(),
            "Failed to open {} ({status})",
            path.display()
        );
        return Ok(());
    }
    let log_path = lian_core::data_dir().join("desktop.log");
    let stderr_stdio = std::fs::create_dir_all(lian_core::data_dir())
        .ok()
        .and_then(|()| {
            std::fs::OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&log_path)
                .ok()
        })
        .map(Stdio::from)
        .unwrap_or_else(Stdio::null);
    let mut command = Command::new(path);
    command
        .env("LIAN_DAEMON_URL", base_url)
        .arg(format!("lian-daemon-url={base_url}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        // Never inherit the caller's stderr pipe: a detached GUI process would keep
        // piped launchers (Node/PowerShell/CI) blocked after the CLI exits.
        .stderr(stderr_stdio);
    if let Some(tok) = token.filter(|t| !t.trim().is_empty()) {
        command.env("LIAN_DAEMON_TOKEN", tok);
    }
    super::daemon::detach(&mut command);
    let mut child = command
        .spawn()
        .with_context(|| format!("Failed to launch native desktop {}", path.display()))?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(300);
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                if let Ok(diag) = std::fs::read_to_string(&log_path) {
                    let trimmed = diag.trim();
                    if !trimmed.is_empty() {
                        let snippet: String = trimmed.chars().take(2048).collect();
                        eprintln!("{snippet}");
                    }
                }
                anyhow::bail!(
                    "Native Lian desktop exited immediately ({status}); reaped=true. Use `lian ui --tui` or `lian ui --web`; see {}.",
                    log_path.display()
                );
            }
            // A successful exit can be single-instance forwarding to an existing UI.
            println!("Native Lian desktop launcher completed ({status})");
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    let proof = match super::process_guard::identity(child.id()) {
        Ok(Some(proof)) => proof,
        result => {
            if let Some(status) = child.try_wait()? {
                anyhow::ensure!(
                    status.success(),
                    "Native desktop exited ({status}); reaped=true; see {}",
                    log_path.display()
                );
                println!("Native Lian desktop launcher completed ({status})");
                return Ok(());
            }
            let error = result
                .err()
                .unwrap_or_else(|| anyhow::anyhow!("Native UI identity is not live"));
            return Err(error
                .context("Native desktop identity is unverified; retain its resources")
                .context(super::daemon::UncertainStartup));
        }
    };
    println!("Started native Lian desktop (pid={})", child.id());
    if std::env::var("LIAN_SMOKE_PROCESS_PROOF").as_deref() == Ok("1") {
        println!(
            "LIAN_PROCESS_PROOF {}",
            serde_json::json!({"pid":child.id(),"start":proof.1.to_string(),"image":proof.0})
        );
    }
    Ok(())
}
