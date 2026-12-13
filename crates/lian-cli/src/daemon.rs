use std::fs::OpenOptions;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result};
use lian_core::{daemon_info_path, data_dir, DaemonInfo, HealthResponse};

pub async fn start(binary: &Path) -> Result<DaemonInfo> {
    let client = client()?;
    if let Some(info) = super::load_daemon_info() {
        let host_matches = std::env::var("LIAN_HOST").map_or(true, |host| host == info.host);
        let port_matches = std::env::var("LIAN_PORT")
            .ok()
            .and_then(|port| port.parse::<u16>().ok())
            .is_none_or(|port| port == 0 || port == info.port);
        if host_matches && port_matches && healthy(&client, &info).await {
            return Ok(info);
        }
    }
    spawn_and_wait(binary).await
}

pub async fn spawn_and_wait(binary: &Path) -> Result<DaemonInfo> {
    std::fs::create_dir_all(data_dir())?;
    let log_path = data_dir().join("liand.log");
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)?;
    let mut command = Command::new(binary);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log));
    detach(&mut command);
    let mut child = command
        .spawn()
        .with_context(|| format!("Failed to spawn {}", binary.display()))?;
    let client = client()?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = child.try_wait()? {
            anyhow::bail!(
                "liand exited during startup ({status}); see {}",
                log_path.display()
            );
        }
        if let Some(info) = super::load_daemon_info() {
            // Ignore stale metadata, including an older daemon on the same port.
            if info.pid == child.id() && healthy(&client, &info).await {
                return Ok(info);
            }
        }
        if tokio::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            if super::load_daemon_info().is_some_and(|info| info.pid == child.id()) {
                let _ = std::fs::remove_file(daemon_info_path());
            }
            anyhow::bail!(
                "liand was not ready within 10 seconds; see {}",
                log_path.display()
            );
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn client() -> Result<reqwest::Client> {
    super::api_client(400)
}

async fn healthy(client: &reqwest::Client, info: &DaemonInfo) -> bool {
    let Ok(response) = client
        .get(format!("{}/v1/health", info.base_url()))
        .send()
        .await
    else {
        return false;
    };
    if !response.status().is_success() {
        return false;
    }
    response
        .json::<HealthResponse>()
        .await
        .is_ok_and(|health| health.ok && health.node.node_id == info.node_id)
}

pub fn detach(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use std::os::windows::process::CommandExt;

        // Prevent detached children (liand.exe, Lian.exe) from inheriting the
        // CLI's own stdio pipes (e.g., PowerShell `| Out-Null` or Node `spawn`):
        // Rust's `Command::spawn` passes bInheritHandles = TRUE without
        // PROC_THREAD_ATTRIBUTE_HANDLE_LIST, so any inheritable stdio handle in
        // `lian.exe` would otherwise stay open until the background process exits.
        type Handle = *mut c_void;
        const STD_INPUT_HANDLE: u32 = (-10i32) as u32;
        const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
        const STD_ERROR_HANDLE: u32 = (-12i32) as u32;
        const HANDLE_FLAG_INHERIT: u32 = 0x0000_0001;
        const INVALID_HANDLE_VALUE: Handle = (-1isize) as Handle;

        #[link(name = "kernel32")]
        extern "system" {
            fn GetStdHandle(n_std_handle: u32) -> Handle;
            fn SetHandleInformation(h_object: Handle, dw_mask: u32, dw_flags: u32) -> i32;
        }

        for std_id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            unsafe {
                let handle = GetStdHandle(std_id);
                if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
                    let _ = SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
                }
            }
        }

        // No inherited console: the daemon must survive its launching PowerShell.
        const DETACHED_PROCESS: u32 = 0x00000008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x00000200;
        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
}
