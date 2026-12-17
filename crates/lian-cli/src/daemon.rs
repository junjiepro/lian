#[cfg(not(windows))]
use std::fs::File;
use std::fs::OpenOptions;
use std::path::Path;
use std::process::Command;
#[cfg(not(windows))]
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result};
use lian_core::{data_dir, DaemonInfo, HealthResponse};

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

#[derive(Debug)]
pub(crate) struct UncertainStartup;

impl std::fmt::Display for UncertainStartup {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Startup child exit is unverified; retain its data and recovery assets")
    }
}

impl std::error::Error for UncertainStartup {}

pub async fn spawn_and_wait(binary: &Path) -> Result<DaemonInfo> {
    let began = tokio::time::Instant::now();
    let deadline = began + Duration::from_secs(10);
    let client = client()?;
    let image = std::fs::canonicalize(binary)?;
    std::fs::create_dir_all(data_dir())?;
    let log_path = data_dir().join("liand.log");
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)?;
    let mut child = spawn_daemon_process(binary, log)
        .with_context(|| format!("Failed to spawn {}", binary.display()))?;
    let capture = super::uninstall::identity(child.id()).and_then(|identity| {
        let (actual, start) = identity.context("Native startup identity is not live")?;
        anyhow::ensure!(actual == image, "Native startup executable mismatch");
        Ok((actual, start))
    });
    let captured = match capture {
        Ok(captured) => captured,
        Err(error) => {
            if let Some(status) = child.try_wait().context(UncertainStartup)? {
                anyhow::bail!("liand exited before startup identity capture ({status}); stage=identity pid={} reaped=true elapsed_ms={}; see {}",
                    child.id(), began.elapsed().as_millis(), log_path.display());
            }
            return Err(error
                .context(format!(
                    "startup stage=identity pid={} reaped=false elapsed_ms={}; see {}",
                    child.id(),
                    began.elapsed().as_millis(),
                    log_path.display()
                ))
                .context(UncertainStartup));
        }
    };
    loop {
        if let Some(status) = child.try_wait().context(UncertainStartup)? {
            anyhow::bail!("liand exited during startup ({status}); stage=readiness pid={} reaped=true elapsed_ms={}; see {}",
                child.id(), began.elapsed().as_millis(), log_path.display());
        }
        if let Some(info) = super::load_daemon_info() {
            // Ignore stale metadata, including an older daemon on the same port.
            let ready = info.pid == child.id()
                && tokio::time::timeout_at(deadline, healthy(&client, &info))
                    .await
                    .unwrap_or(false);
            if ready {
                if super::uninstall::identity(child.id()).context(UncertainStartup)?
                    != Some(captured.clone())
                {
                    return Err(anyhow::anyhow!(
                        "startup stage=ready.identity pid={} reaped=false",
                        child.id()
                    )
                    .context(UncertainStartup));
                }
                return Ok(info);
            }
        }
        if tokio::time::Instant::now() >= deadline {
            let primary = format!("liand was not ready within 10 seconds; stage=readiness pid={} elapsed_ms={}; see {}",
                child.id(), began.elapsed().as_millis(), log_path.display());
            if let Err(cleanup) = stop_startup_child(&mut child, &captured).await {
                return Err(cleanup
                    .context(format!("{primary}; cleanup=unverified reaped=false"))
                    .context(UncertainStartup));
            }
            anyhow::bail!("{primary}; cleanup=exited reaped=true");
        }
        tokio::time::sleep_until(
            (tokio::time::Instant::now() + Duration::from_millis(100)).min(deadline),
        )
        .await;
    }
}

async fn stop_startup_child(
    child: &mut SpawnedDaemon,
    captured: &super::process_guard::Identity,
) -> Result<()> {
    if child.try_wait()?.is_some() {
        return Ok(());
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    let watch = super::process_guard::ExitWatch::capture(child.id(), captured);
    let mut watch = match watch {
        Ok(watch) => watch,
        Err(error) => {
            if child.try_wait()?.is_some() {
                return Ok(());
            }
            return Err(error).context("Startup child identity changed; refusing to interrupt");
        }
    };
    if let Err(error) = watch.interrupt() {
        // A direct child wait is exact reap proof, but an uncertain Windows
        // taskkill command must not be mistaken for a completed cleanup.
        #[cfg(not(windows))]
        if child.try_wait()?.is_some() {
            return Ok(());
        }
        return Err(error);
    }
    loop {
        if child.try_wait()?.is_some() {
            return Ok(());
        }
        anyhow::ensure!(
            tokio::time::Instant::now() < deadline,
            "Startup child did not exit after graceful interrupt"
        );
        tokio::time::sleep_until(
            (tokio::time::Instant::now() + Duration::from_millis(50)).min(deadline),
        )
        .await;
    }
}

#[cfg(not(windows))]
struct SpawnedDaemon(std::process::Child);

#[cfg(not(windows))]
impl SpawnedDaemon {
    fn id(&self) -> u32 {
        self.0.id()
    }

    fn try_wait(&mut self) -> std::io::Result<Option<String>> {
        self.0.try_wait().map(|opt| opt.map(|s| s.to_string()))
    }
}

#[cfg(not(windows))]
fn spawn_daemon_process(binary: &Path, log: File) -> std::io::Result<SpawnedDaemon> {
    let mut command = Command::new(binary);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log));
    detach(&mut command);
    command.spawn().map(SpawnedDaemon)
}

#[cfg(windows)]
mod win_spawn {
    use std::ffi::c_void;
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;

    type Handle = *mut c_void;

    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const EXTENDED_STARTUPINFO_PRESENT: u32 = 0x0008_0000;
    const STARTF_USESTDHANDLES: u32 = 0x0000_0100;
    const HANDLE_FLAG_INHERIT: u32 = 0x0000_0001;
    const PROC_THREAD_ATTRIBUTE_HANDLE_LIST: usize = 0x0002_0002;
    const WAIT_OBJECT_0: u32 = 0x0000_0000;

    #[repr(C)]
    struct StartupInfoW {
        cb: u32,
        lp_reserved: *mut u16,
        lp_desktop: *mut u16,
        lp_title: *mut u16,
        dw_x: u32,
        dw_y: u32,
        dw_x_size: u32,
        dw_y_size: u32,
        dw_x_count_chars: u32,
        dw_y_count_chars: u32,
        dw_fill_attribute: u32,
        dw_flags: u32,
        w_show_window: u16,
        cb_reserved2: u16,
        lp_reserved2: *mut u8,
        h_std_input: Handle,
        h_std_output: Handle,
        h_std_error: Handle,
    }

    #[repr(C)]
    struct StartupInfoExW {
        startup_info: StartupInfoW,
        lp_attribute_list: *mut c_void,
    }

    #[repr(C)]
    struct ProcessInformation {
        h_process: Handle,
        h_thread: Handle,
        dw_process_id: u32,
        dw_thread_id: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn InitializeProcThreadAttributeList(
            lp_attribute_list: *mut c_void,
            dw_attribute_count: u32,
            dw_flags: u32,
            lp_size: *mut usize,
        ) -> i32;
        fn UpdateProcThreadAttribute(
            lp_attribute_list: *mut c_void,
            dw_flags: u32,
            attribute: usize,
            lp_value: *const c_void,
            cb_size: usize,
            lp_previous_value: *mut c_void,
            lp_return_size: *mut usize,
        ) -> i32;
        fn DeleteProcThreadAttributeList(lp_attribute_list: *mut c_void);
        fn CreateProcessW(
            lp_application_name: *const u16,
            lp_command_line: *mut u16,
            lp_process_attributes: *const c_void,
            lp_thread_attributes: *const c_void,
            b_inherit_handles: i32,
            dw_creation_flags: u32,
            lp_environment: *const c_void,
            lp_current_directory: *const u16,
            lp_startup_info: *const StartupInfoExW,
            lp_process_information: *mut ProcessInformation,
        ) -> i32;
        fn SetHandleInformation(h_object: Handle, dw_mask: u32, dw_flags: u32) -> i32;
        fn CloseHandle(h_object: Handle) -> i32;
        fn WaitForSingleObject(h_handle: Handle, dw_milliseconds: u32) -> u32;
        fn GetExitCodeProcess(h_process: Handle, lp_exit_code: *mut u32) -> i32;
    }

    pub struct SpawnedDaemon {
        handle: Handle,
        pid: u32,
    }

    impl SpawnedDaemon {
        pub fn id(&self) -> u32 {
            self.pid
        }

        pub fn try_wait(&mut self) -> io::Result<Option<String>> {
            let status = unsafe { WaitForSingleObject(self.handle, 0) };
            if status == WAIT_OBJECT_0 {
                let mut code: u32 = 0;
                if unsafe { GetExitCodeProcess(self.handle, &mut code) } != 0 {
                    return Ok(Some(format!("exit code: {code}")));
                }
                return Ok(Some("exited".to_string()));
            }
            if status != 258 {
                return Err(io::Error::last_os_error());
            }
            Ok(None)
        }
    }

    impl Drop for SpawnedDaemon {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                unsafe {
                    let _ = CloseHandle(self.handle);
                }
            }
        }
    }

    struct AttrListGuard(*mut c_void);

    impl Drop for AttrListGuard {
        fn drop(&mut self) {
            unsafe {
                DeleteProcThreadAttributeList(self.0);
            }
        }
    }

    fn quote_exe_for_cmdline(binary: &Path) -> Vec<u16> {
        let mut cmd = Vec::new();
        cmd.push(b'"' as u16);
        let mut backslashes = 0usize;
        for unit in binary.as_os_str().encode_wide() {
            if unit == b'\\' as u16 {
                backslashes += 1;
                cmd.push(unit);
            } else if unit == b'"' as u16 {
                for _ in 0..backslashes {
                    cmd.push(b'\\' as u16);
                }
                backslashes = 0;
                cmd.push(b'\\' as u16);
                cmd.push(unit);
            } else {
                backslashes = 0;
                cmd.push(unit);
            }
        }
        for _ in 0..backslashes {
            cmd.push(b'\\' as u16);
        }
        cmd.push(b'"' as u16);
        cmd.push(0);
        cmd
    }

    /// Spawn `liand.exe` with `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` restricted strictly
    /// to `[NUL, liand.log]` so no ancestor pipe handle (for example Node -> PowerShell
    /// `| Out-Null` -> `lian.exe`) can ever be inherited by the background daemon.
    pub fn spawn_daemon_process(binary: &Path, log: File) -> io::Result<SpawnedDaemon> {
        let nul = OpenOptions::new().read(true).open("NUL")?;
        let nul_h: Handle = nul.as_raw_handle();
        let log_h: Handle = log.as_raw_handle();

        for handle in [nul_h, log_h] {
            if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) }
                == 0
            {
                return Err(io::Error::last_os_error());
            }
        }

        // Keep `handles` and `attr_buf` declared before `_attr_guard` so
        // `DeleteProcThreadAttributeList` runs before either buffer is dropped.
        let handles: [Handle; 2] = [nul_h, log_h];
        let mut attr_size: usize = 0;
        unsafe {
            let _ = InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut attr_size);
        }
        if attr_size == 0 {
            return Err(io::Error::last_os_error());
        }
        let words = attr_size.div_ceil(std::mem::size_of::<usize>());
        let mut attr_buf = vec![0usize; words];
        let attr_ptr = attr_buf.as_mut_ptr().cast::<c_void>();
        if unsafe { InitializeProcThreadAttributeList(attr_ptr, 1, 0, &mut attr_size) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let _attr_guard = AttrListGuard(attr_ptr);

        if unsafe {
            UpdateProcThreadAttribute(
                attr_ptr,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                handles.as_ptr().cast::<c_void>(),
                std::mem::size_of_val(&handles),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }

        let mut app_name: Vec<u16> = binary.as_os_str().encode_wide().collect();
        app_name.push(0);
        let mut cmd_line = quote_exe_for_cmdline(binary);

        let mut si: StartupInfoExW = unsafe { std::mem::zeroed() };
        si.startup_info.cb = std::mem::size_of::<StartupInfoExW>() as u32;
        si.startup_info.dw_flags = STARTF_USESTDHANDLES;
        si.startup_info.h_std_input = nul_h;
        si.startup_info.h_std_output = log_h;
        si.startup_info.h_std_error = log_h;
        si.lp_attribute_list = attr_ptr;

        let mut pi: ProcessInformation = unsafe { std::mem::zeroed() };
        let flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | EXTENDED_STARTUPINFO_PRESENT;
        let ok = unsafe {
            CreateProcessW(
                app_name.as_ptr(),
                cmd_line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
                flags,
                std::ptr::null(),
                std::ptr::null(),
                &si,
                &mut pi,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        if !pi.h_thread.is_null() {
            unsafe {
                let _ = CloseHandle(pi.h_thread);
            }
        }
        Ok(SpawnedDaemon {
            handle: pi.h_process,
            pid: pi.dw_process_id,
        })
    }
}

#[cfg(windows)]
use win_spawn::{spawn_daemon_process, SpawnedDaemon};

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
