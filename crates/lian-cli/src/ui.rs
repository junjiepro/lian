use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result};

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
    anyhow::bail!("Packaged Lian TUI is not installed. Re-run the installer for a release with tui/ bundled, or set LIAN_TUI_BIN to a packaged TUI executable.");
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

pub fn launch(path: &Path, base_url: &str, token: Option<&str>) -> Result<()> {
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
    let mut command = Command::new(path);
    command
        .env("LIAN_DAEMON_URL", base_url)
        .arg(format!("lian-daemon-url={base_url}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(tok) = token.filter(|t| !t.trim().is_empty()) {
        command.env("LIAN_DAEMON_TOKEN", tok);
    }
    super::daemon::detach(&mut command);
    let child = command
        .spawn()
        .with_context(|| format!("Failed to launch native desktop {}", path.display()))?;
    println!("Started native Lian desktop (pid={})", child.id());
    Ok(())
}
