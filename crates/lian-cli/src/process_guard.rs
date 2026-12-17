//! Native local process identity and exit observation. Absence of HTTP is not exit proof.
use std::path::PathBuf;

use anyhow::{Context, Result};

pub(crate) type Identity = (PathBuf, u64);

fn valid_pid(pid: u32) -> Result<()> {
    anyhow::ensure!(
        pid > 1 && pid != std::process::id() && pid <= i32::MAX as u32,
        "Refusing an invalid local process PID"
    );
    Ok(())
}

fn os_error(stage: &str) -> anyhow::Error {
    anyhow::anyhow!(
        "Native process [{stage}] failed (os_code={:?})",
        std::io::Error::last_os_error().raw_os_error()
    )
}

#[cfg(target_os = "linux")]
pub(crate) fn identity(pid: u32) -> Result<Option<Identity>> {
    use std::os::unix::fs::MetadataExt;
    valid_pid(pid)?;
    let base = PathBuf::from(format!("/proc/{pid}"));
    let stat = match std::fs::read_to_string(base.join("stat")) {
        Ok(stat) => stat,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("Native process [linux.stat]"),
    };
    anyhow::ensure!(stat.len() <= 4096, "Invalid process metadata");
    anyhow::ensure!(
        stat.split_whitespace()
            .next()
            .and_then(|part| part.parse::<u32>().ok())
            == Some(pid),
        "Native process PID mismatch"
    );
    let mut fields =
        stat[stat.rfind(')').context("Invalid process stat")? + 1..].split_whitespace();
    if matches!(fields.next(), Some("Z" | "X" | "x")) {
        return Ok(None);
    }
    let start = fields
        .nth(18)
        .and_then(|part| part.parse::<u64>().ok())
        .filter(|start| *start > 0)
        .context("Missing process start time")?;
    anyhow::ensure!(
        std::fs::metadata(&base)?.uid() == unsafe { libc::geteuid() },
        "Local process belongs to another user"
    );
    Ok(Some((std::fs::canonicalize(base.join("exe"))?, start)))
}

#[cfg(windows)]
pub(crate) fn identity(pid: u32) -> Result<Option<Identity>> {
    Ok(windows::Process::open(pid)?.map(|process| process.identity.clone()))
}

#[cfg(target_os = "macos")]
pub(crate) fn identity(pid: u32) -> Result<Option<Identity>> {
    darwin::identity(pid)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(crate) fn identity(pid: u32) -> Result<Option<Identity>> {
    valid_pid(pid)?;
    anyhow::bail!("Native local process identity is unavailable on this platform")
}

/// Capture before shutdown, then retain the same kernel observer through exit.
pub(crate) struct ExitWatch {
    pid: u32,
    identity: Identity,
    exited: bool,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fd: Option<std::os::fd::OwnedFd>,
    #[cfg(windows)]
    process: Option<windows::Process>,
}

impl ExitWatch {
    pub(crate) fn capture(pid: u32, expected: &Identity) -> Result<Self> {
        valid_pid(pid)?;
        let mut watch = Self {
            pid,
            identity: expected.clone(),
            exited: false,
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            fd: None,
            #[cfg(windows)]
            process: None,
        };
        match identity(pid)? {
            Some(actual) => anyhow::ensure!(
                actual == *expected,
                "Local process identity changed before observation"
            ),
            None => {
                watch.exited = true;
                return Ok(watch);
            }
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::FromRawFd;
            let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
            if fd < 0 {
                if std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
                    watch.exited = true;
                    return Ok(watch);
                }
                return Err(os_error("linux.pidfd-open"));
            }
            watch.fd = Some(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd as i32) });
        }
        #[cfg(target_os = "macos")]
        {
            watch.fd = darwin::exit_watch(pid)?;
            if watch.fd.is_none() {
                watch.exited = true;
                return Ok(watch);
            }
        }
        #[cfg(windows)]
        {
            watch.process = windows::Process::open(pid)?;
            let Some(process) = &watch.process else {
                watch.exited = true;
                return Ok(watch);
            };
            anyhow::ensure!(
                process.identity == *expected,
                "Windows process changed while binding its handle"
            );
            return Ok(watch);
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let current = identity(pid)?;
            anyhow::ensure!(
                current.as_ref() == Some(expected) || (current.is_none() && watch.exited()?),
                "Local process changed while binding its exit observer"
            );
            return Ok(watch);
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        anyhow::bail!("Native local process exit observation is unavailable on this platform")
    }

    pub(crate) fn exited(&mut self) -> Result<bool> {
        if self.exited {
            return Ok(true);
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            let mut event = libc::pollfd {
                fd: self
                    .fd
                    .as_ref()
                    .context("Missing native process observer")?
                    .as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let count = unsafe { libc::poll(&mut event, 1, 0) };
            if count < 0 {
                return Err(os_error("linux.pidfd-poll"));
            }
            anyhow::ensure!(
                event.revents & (libc::POLLERR | libc::POLLNVAL) == 0,
                "Invalid native process observer"
            );
            self.exited = count > 0 && event.revents & libc::POLLIN != 0;
        }
        #[cfg(target_os = "macos")]
        {
            use std::os::fd::AsRawFd;
            self.exited = darwin::exited(
                self.fd
                    .as_ref()
                    .context("Missing native process observer")?
                    .as_raw_fd(),
                self.pid,
            )?;
        }
        #[cfg(windows)]
        {
            self.exited = self
                .process
                .as_ref()
                .context("Missing native process handle")?
                .exited()?;
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        anyhow::bail!("Native process exit observation is unavailable on this platform");
        Ok(self.exited)
    }

    pub(crate) fn interrupt(&mut self) -> Result<()> {
        if self.exited()? {
            return Ok(());
        }
        anyhow::ensure!(
            identity(self.pid)?.as_ref() == Some(&self.identity),
            "Local process changed before graceful interrupt"
        );
        #[cfg(target_os = "linux")]
        let sent = {
            use std::os::fd::AsRawFd;
            (unsafe {
                libc::syscall(
                    libc::SYS_pidfd_send_signal,
                    self.fd
                        .as_ref()
                        .context("Missing native process observer")?
                        .as_raw_fd(),
                    libc::SIGINT,
                    std::ptr::null::<libc::siginfo_t>(),
                    0,
                )
            }) == 0
        };
        #[cfg(target_os = "macos")]
        let sent = {
            anyhow::ensure!(darwin::owned_child(self.pid, self.identity.1)?,
                "Darwin numeric interrupts require an owned unreaped child; use native exit observation otherwise");
            (unsafe { libc::kill(self.pid as i32, libc::SIGINT) }) == 0
        };
        #[cfg(windows)]
        let sent = windows::interrupt(self.pid)?;
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        let sent = false;
        anyhow::ensure!(
            sent || self.exited()?,
            "Verified graceful process interrupt failed"
        );
        Ok(())
    }
}

/// Internal smoke controller: bind native identity before accepting a teardown action.
pub(crate) fn command(
    pid: u32,
    start: u64,
    image: &std::path::Path,
    timeout_secs: u64,
) -> Result<()> {
    use std::io::{Read, Write};
    anyhow::ensure!(
        start > 0 && (1..=30).contains(&timeout_secs) && image.is_absolute(),
        "Invalid process-watch request"
    );
    let expected = (std::fs::canonicalize(image)?, start);
    let mut watch = ExitWatch::capture(pid, &expected)?;
    println!("{}", serde_json::json!({"ready":true,"pid":pid}));
    std::io::stdout().flush()?;
    let mut action = String::new();
    std::io::stdin().take(33).read_to_string(&mut action)?;
    anyhow::ensure!(action.len() <= 32, "Invalid process-watch action");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
    match action.trim() {
        "interrupt" => watch.interrupt()?,
        "wait" | "" => {}
        _ => anyhow::bail!("Invalid process-watch action"),
    }
    while !watch.exited()? {
        anyhow::ensure!(
            std::time::Instant::now() < deadline,
            "Native process exit is unverified; retain its data and recovery assets"
        );
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    println!("{}", serde_json::json!({"exited":true,"pid":pid}));
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
fn birth_micros(seconds: u64, micros: u64) -> Result<u64> {
    anyhow::ensure!(
        seconds > 0 && micros < 1_000_000,
        "Invalid native process birth time"
    );
    seconds
        .checked_mul(1_000_000)
        .and_then(|value| value.checked_add(micros))
        .context("Native process birth time overflow")
}

#[cfg(target_os = "macos")]
mod darwin {
    use super::*;
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    #[link(name = "proc")]
    extern "C" {}

    fn bsd_info(pid: u32) -> Result<Option<libc::proc_bsdinfo>> {
        valid_pid(pid)?;
        let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
        let read = unsafe {
            libc::proc_pidinfo(
                pid as i32,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size,
            )
        };
        if read <= 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
                return Ok(None);
            }
            return Err(os_error("darwin.bsd-info"));
        }
        anyhow::ensure!(read == size, "Native Darwin process metadata was truncated");
        let info = unsafe { info.assume_init() };
        anyhow::ensure!(
            info.pbi_pid == pid && info.pbi_uid == unsafe { libc::geteuid() },
            "Darwin process PID or owner mismatch"
        );
        if info.pbi_status == libc::SZOMB {
            return Ok(None);
        }
        birth_micros(info.pbi_start_tvsec, info.pbi_start_tvusec)?;
        Ok(Some(info))
    }

    pub(super) fn owned_child(pid: u32, birth: u64) -> Result<bool> {
        let Some(info) = bsd_info(pid)? else {
            return Ok(false);
        };
        Ok(info.pbi_ppid == std::process::id()
            && birth_micros(info.pbi_start_tvsec, info.pbi_start_tvusec)? == birth)
    }

    pub(super) fn identity(pid: u32) -> Result<Option<Identity>> {
        let Some(before) = bsd_info(pid)? else {
            return Ok(None);
        };
        let birth = birth_micros(before.pbi_start_tvsec, before.pbi_start_tvusec)?;
        let mut bytes = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let read = unsafe {
            libc::proc_pidpath(pid as i32, bytes.as_mut_ptr().cast(), bytes.len() as u32)
        };
        if read <= 0 {
            return Err(os_error("darwin.image"));
        }
        anyhow::ensure!(
            read as usize <= bytes.len(),
            "Invalid native Darwin image length"
        );
        let end = bytes
            .iter()
            .position(|byte| *byte == 0)
            .context("Unterminated native Darwin image")?;
        anyhow::ensure!(
            end > 0 && end <= read as usize,
            "Invalid native Darwin image"
        );
        let image = std::fs::canonicalize(std::path::Path::new(std::ffi::OsStr::from_bytes(
            &bytes[..end],
        )))?;
        let after = bsd_info(pid)?.context("Darwin process exited during image inspection")?;
        anyhow::ensure!(
            birth_micros(after.pbi_start_tvsec, after.pbi_start_tvusec)? == birth,
            "Darwin process birth changed during image inspection"
        );
        Ok(Some((image, birth)))
    }

    pub(super) fn exit_watch(pid: u32) -> Result<Option<OwnedFd>> {
        let raw = unsafe { libc::kqueue() };
        if raw < 0 {
            return Err(os_error("darwin.kqueue"));
        }
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        anyhow::ensure!(
            unsafe { libc::fcntl(raw, libc::F_SETFD, libc::FD_CLOEXEC) } == 0,
            "Cannot protect native exit-observer descriptor"
        );
        let event = libc::kevent {
            ident: pid as libc::uintptr_t,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD | libc::EV_ENABLE | libc::EV_ONESHOT,
            fflags: libc::NOTE_EXIT,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        let zero = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        if unsafe { libc::kevent(raw, &event, 1, std::ptr::null_mut(), 0, &zero) } < 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
                return Ok(None);
            }
            return Err(os_error("darwin.exit-bind"));
        }
        Ok(Some(fd))
    }

    pub(super) fn exited(fd: i32, pid: u32) -> Result<bool> {
        let mut event = std::mem::MaybeUninit::<libc::kevent>::zeroed();
        let zero = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        let count = unsafe { libc::kevent(fd, std::ptr::null(), 0, event.as_mut_ptr(), 1, &zero) };
        if count < 0 {
            return Err(os_error("darwin.exit-poll"));
        }
        if count == 0 {
            return Ok(false);
        }
        let event = unsafe { event.assume_init() };
        anyhow::ensure!(
            event.ident == pid as libc::uintptr_t
                && event.filter == libc::EVFILT_PROC
                && event.flags & libc::EV_ERROR == 0
                && event.fflags & libc::NOTE_EXIT != 0,
            "Invalid native Darwin exit event"
        );
        Ok(true)
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::ffi::c_void;
    type Handle = *mut c_void;
    #[derive(Clone, Copy, Default)]
    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
        fn GetProcessTimes(
            handle: Handle,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
        fn QueryFullProcessImageNameW(
            handle: Handle,
            flags: u32,
            name: *mut u16,
            size: *mut u32,
        ) -> i32;
        fn CloseHandle(handle: Handle) -> i32;
        fn WaitForSingleObject(handle: Handle, timeout: u32) -> u32;
    }
    pub(super) struct Process {
        handle: Handle,
        pub(super) identity: Identity,
    }
    impl Drop for Process {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
    impl Process {
        pub(super) fn open(pid: u32) -> Result<Option<Self>> {
            use std::os::windows::ffi::OsStringExt;
            valid_pid(pid)?;
            let handle = unsafe { OpenProcess(0x101000, 0, pid) };
            if handle.is_null() {
                if std::io::Error::last_os_error().raw_os_error() == Some(87) {
                    return Ok(None);
                }
                return Err(os_error("windows.open"));
            }
            let mut process = Self {
                handle,
                identity: (PathBuf::new(), 0),
            };
            if process.exited()? {
                return Ok(None);
            }
            let mut times = [FileTime::default(); 4];
            let pointer = times.as_mut_ptr();
            if unsafe {
                GetProcessTimes(
                    handle,
                    pointer,
                    pointer.add(1),
                    pointer.add(2),
                    pointer.add(3),
                )
            } == 0
            {
                return Err(os_error("windows.birth"));
            }
            let birth = ((times[0].high as u64) << 32) | times[0].low as u64;
            anyhow::ensure!(birth > 0, "Invalid native Windows process birth");
            let mut name = [0u16; 32768];
            let mut size = name.len() as u32;
            if unsafe { QueryFullProcessImageNameW(handle, 0, name.as_mut_ptr(), &mut size) } == 0 {
                return Err(os_error("windows.image"));
            }
            anyhow::ensure!(
                size > 0 && size as usize <= name.len(),
                "Invalid native Windows image length"
            );
            process.identity = (
                std::fs::canonicalize(PathBuf::from(std::ffi::OsString::from_wide(
                    &name[..size as usize],
                )))?,
                birth,
            );
            if process.exited()? {
                return Ok(None);
            }
            Ok(Some(process))
        }
        pub(super) fn exited(&self) -> Result<bool> {
            match unsafe { WaitForSingleObject(self.handle, 0) } {
                0 => Ok(true),
                258 => Ok(false),
                _ => Err(os_error("windows.exit-wait")),
            }
        }
    }
    pub(super) fn interrupt(pid: u32) -> Result<bool> {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        let mut child = Command::new("taskkill")
            .args(["/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x08000000)
            .spawn()
            .context("Cannot start verified graceful interrupt")?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(status.success());
            }
            anyhow::ensure!(
                std::time::Instant::now() < deadline,
                "Graceful interrupt command exit is unverified"
            );
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_invalid_local_identity_and_birth() {
        for pid in [0, 1, std::process::id(), u32::MAX] {
            assert!(valid_pid(pid).is_err());
        }
        assert_eq!(birth_micros(2, 3).unwrap(), 2_000_003);
        for (seconds, micros) in [(0, 0), (1, 1_000_000), (u64::MAX, 0)] {
            assert!(birth_micros(seconds, micros).is_err());
        }
    }
}
