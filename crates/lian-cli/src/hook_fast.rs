//! Pre-Tokio, zero-copy synchronous fast path for `lian hook <provider>`.
//!
//! Ordinary fire-and-forget hooks run from a Linux ELF `.init_array` constructor before
//! Rust runtime startup; other platforms and complex forms run on line 1 of `main()`
//! before Clap, Tokio, reqwest, or serde_json.
//! Plugin hooks add a bounded ownership guard without changing the ordinary path.
//! Fire-and-forget hooks keep their <= 200ms budget and exit `0` silently on failure.
//! Claude Code `--wait` uses a separate synchronous HTTP permission exchange and
//! returns `{}` on failure so the agent falls back to its native terminal prompt.

use std::ffi::OsStr;
use std::io::{BufRead, BufReader, IsTerminal, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

const MAX_PAYLOAD_BYTES: usize = 256 * 1024; // 256 KiB
#[cfg(unix)]
const MAX_IPC_FRAME_BYTES: usize = 256 * 1024; // Matches liand/src/ipc.rs
const TOTAL_BUDGET_MS: u64 = 200;
const OP_TIMEOUT_MS: u64 = 150;
const MAX_WAIT_PAYLOAD_BYTES: usize = 512 * 1024;
const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;

struct FastHookArgs {
    data_dir: Option<PathBuf>,
    provider: String,
    payload_arg: Option<Vec<u8>>,
    wait: bool,
    plugin_hooks: bool,
    timeout_secs: u64,
}

struct FastDaemonInfo {
    host: String,
    port: u16,
    token: String,
    #[cfg_attr(not(unix), allow(dead_code))]
    ipc_path: Option<String>,
}

/// Inspect `std::env::args_os()` and handle `lian [--data-dir <dir>] hook <provider> [payload]`
/// synchronously without starting Tokio or Clap.
///
/// Returns `Some(ExitCode::SUCCESS)` if handled, or `None` to fall through to the normal CLI.
pub fn try_run_fast() -> Option<ExitCode> {
    let args = parse_fast_args(std::env::args_os().skip(1))?;
    if args.plugin_hooks && args.wait {
        let _ = std::io::stdout().lock().write_all(b"{}\n");
        return Some(ExitCode::SUCCESS);
    }
    if args.wait {
        run_wait(
            args.data_dir,
            &args.provider,
            args.payload_arg,
            args.timeout_secs,
        );
        return Some(ExitCode::SUCCESS);
    }
    if args.plugin_hooks {
        run_plugin_hook(args.data_dir, &args.provider, args.payload_arg);
        return Some(ExitCode::SUCCESS);
    }
    deliver_hook(args.data_dir, &args.provider, args.payload_arg, true);
    Some(ExitCode::SUCCESS)
}

fn run_plugin_hook(data_dir: Option<PathBuf>, provider: &str, payload_arg: Option<Vec<u8>>) {
    let deadline = Instant::now() + Duration::from_millis(TOTAL_BUDGET_MS);
    let data_dir = resolve_data_dir(data_dir);
    if provider != "claude-code" || !super::uninstall::plugin_hooks_owned(&data_dir) {
        return;
    }
    let info_bytes = match std::fs::read(data_dir.join("daemon.json")) {
        Ok(b) => b,
        Err(_) => return,
    };
    let Some(info) = parse_daemon_json(&info_bytes) else {
        return;
    };
    let Some(body) = read_plugin_payload(payload_arg) else {
        return;
    };
    if !plugin_event_allowed(&body) {
        return;
    }
    send_hook(&data_dir, provider, &info, &body, deadline, true);
}

fn deliver_hook(
    data_dir: Option<PathBuf>,
    provider: &str,
    payload_arg: Option<Vec<u8>>,
    await_ack: bool,
) {
    let deadline = Instant::now() + Duration::from_millis(TOTAL_BUDGET_MS);
    let data_dir = resolve_data_dir(data_dir);
    let info_bytes = match std::fs::read(data_dir.join("daemon.json")) {
        Ok(b) => b,
        Err(_) => return,
    };
    let Some(info) = parse_daemon_json(&info_bytes) else {
        return;
    };
    let body = read_payload(payload_arg);
    send_hook(&data_dir, provider, &info, &body, deadline, await_ack);
}

fn send_hook(
    data_dir: &Path,
    provider: &str,
    info: &FastDaemonInfo,
    body: &[u8],
    deadline: Instant,
    await_ack: bool,
) {
    #[cfg(not(unix))]
    let _ = data_dir;
    #[cfg(unix)]
    if provider != "acp" {
        // ACP's JSON-RPC adapter is an HTTP route, not a legacy IPC provider.
        let sock_path = info
            .ipc_path
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| data_dir.join("liand.sock"));

        if send_via_unix(&sock_path, provider, &info.token, body, deadline, await_ack) {
            return;
        }
    }

    send_via_tcp(&info.host, info.port, provider, &info.token, body, deadline);
}

/// Linux ELF constructor: run the ordinary fire-and-forget hook path before Rust's
/// `main` runtime startup, then exit without touching `main`. Complex forms (`--wait`,
/// `--plugin-hooks`, `--help`, overrides) fall through to normal CLI parsing.
#[cfg(target_os = "linux")]
mod premain {
    use super::*;
    use std::ffi::{c_char, c_int, CStr, OsStr};
    use std::os::unix::ffi::OsStrExt;

    #[used]
    #[link_section = ".init_array"]
    static INIT: extern "C" fn(c_int, *const *const c_char, *const *const c_char) = init;

    extern "C" fn init(argc: c_int, argv: *const *const c_char, _envp: *const *const c_char) {
        if argc <= 1 || argv.is_null() {
            return;
        }
        // Never intercept help: Clap must render it normally.
        for i in 1..argc {
            let ptr = unsafe { *argv.add(i as usize) };
            if ptr.is_null() {
                return;
            }
            if unsafe { CStr::from_ptr(ptr) }.to_bytes() == b"--help" {
                return;
            }
        }
        let mut ptrs = Vec::with_capacity(argc as usize);
        for i in 1..argc {
            let ptr = unsafe { *argv.add(i as usize) };
            if ptr.is_null() {
                return;
            }
            ptrs.push(unsafe { OsStr::from_bytes(CStr::from_ptr(ptr).to_bytes()) });
        }
        let Some(args) = parse_fast_args(ptrs) else {
            return;
        };
        if args.wait || args.plugin_hooks || args.provider == "acp" {
            return;
        }
        unsafe {
            libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        }
        deliver_hook(args.data_dir, &args.provider, args.payload_arg, false);
        unsafe { libc::_exit(0) };
    }
}

/// Also used after Clap for global options such as `--url`, before Tokio starts.
/// Permissions always go to the local daemon, never to an overridden remote URL.
pub fn run_wait(
    data_dir: Option<PathBuf>,
    provider: &str,
    payload_arg: Option<Vec<u8>>,
    timeout_secs: u64,
) {
    let response = if provider == "claude-code" {
        permission_reply(
            resolve_data_dir(data_dir),
            payload_arg,
            timeout_secs.clamp(1, 115),
        )
    } else {
        None
    };
    let mut stdout = std::io::stdout().lock();
    let _ = stdout.write_all(response.as_deref().unwrap_or(b"{}"));
    let _ = stdout.write_all(b"\n");
}

fn permission_reply(
    data_dir: PathBuf,
    payload_arg: Option<Vec<u8>>,
    timeout_secs: u64,
) -> Option<Vec<u8>> {
    let mut info_bytes = Vec::new();
    std::fs::File::open(data_dir.join("daemon.json"))
        .ok()?
        .take(MAX_HTTP_HEADER_BYTES as u64 + 1)
        .read_to_end(&mut info_bytes)
        .ok()?;
    if info_bytes.len() > MAX_HTTP_HEADER_BYTES {
        return None;
    }
    let info = parse_daemon_json(&info_bytes)?;
    if info.port == 0 || info.token.is_empty() || info.token.bytes().any(|b| b.is_ascii_control()) {
        return None;
    }
    // Discover/connect before touching stdin: even an open pipe cannot delay offline fallback.
    let addr = permission_tcp_addr(&info.host, info.port)?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(250)).ok()?;
    stream.set_nodelay(true).ok()?;
    stream
        .set_write_timeout(Some(Duration::from_millis(250)))
        .ok()?;
    let read_timeout = Duration::from_secs(timeout_secs + 5);
    stream.set_read_timeout(Some(read_timeout)).ok()?;

    let body = match payload_arg {
        Some(body) => body,
        None => {
            let stdin = std::io::stdin();
            let mut body = Vec::new();
            if !stdin.is_terminal() {
                stdin
                    .take(MAX_WAIT_PAYLOAD_BYTES as u64 + 1)
                    .read_to_end(&mut body)
                    .ok()?;
            }
            if body.iter().all(|b| b.is_ascii_whitespace()) {
                body = b"{}".to_vec();
            }
            body
        }
    };
    if body.len() > MAX_WAIT_PAYLOAD_BYTES
        || !serde_json::from_slice::<serde_json::Value>(&body)
            .ok()?
            .is_object()
    {
        return None;
    }
    let header = format!(
        "POST /v1/hooks/claude-code/permission?timeout_secs={timeout_secs} HTTP/1.1\r\n\
         Host: {addr}\r\n\
         Authorization: Bearer {}\r\n\
         Content-Type: application/json\r\n\
         Connection: close\r\n\
         Content-Length: {}\r\n\r\n",
        info.token,
        body.len()
    );
    stream.write_all(header.as_bytes()).ok()?;
    stream.write_all(&body).ok()?;
    let response = read_permission_response(stream, read_timeout)?;
    serde_json::from_slice::<serde_json::Value>(&response)
        .ok()?
        .is_object()
        .then_some(response)
}

/// An absolute read deadline prevents a trickling response from extending the hook timeout.
struct WaitStream {
    stream: TcpStream,
    deadline: Instant,
}

impl Read for WaitStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let timeout = self
            .deadline
            .checked_duration_since(Instant::now())
            .filter(|timeout| !timeout.is_zero())
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::TimedOut))?;
        self.stream.set_read_timeout(Some(timeout))?;
        self.stream.read(buf)
    }
}

fn http_line(reader: &mut impl BufRead, budget: &mut usize) -> Option<Vec<u8>> {
    let mut line = Vec::new();
    reader
        .take(*budget as u64)
        .read_until(b'\n', &mut line)
        .ok()?;
    *budget = budget.checked_sub(line.len())?;
    line.strip_suffix(b"\r\n")?;
    line.truncate(line.len() - 2);
    Some(line)
}

fn read_permission_response(stream: TcpStream, timeout: Duration) -> Option<Vec<u8>> {
    let mut reader = BufReader::new(WaitStream {
        stream,
        deadline: Instant::now() + timeout,
    });
    let mut budget = MAX_HTTP_HEADER_BYTES;
    let status_line = http_line(&mut reader, &mut budget)?;
    let mut status = std::str::from_utf8(&status_line)
        .ok()?
        .split_ascii_whitespace();
    if !matches!(status.next()?, "HTTP/1.1" | "HTTP/1.0") || status.next()? != "200" {
        return None;
    }
    let mut content_length = None;
    let mut chunked = false;
    loop {
        let line = http_line(&mut reader, &mut budget)?;
        if line.is_empty() {
            break;
        }
        let (name, value) = std::str::from_utf8(&line).ok()?.split_once(':')?;
        if name.eq_ignore_ascii_case("content-length") {
            let length = value.trim().parse::<usize>().ok()?;
            if length > MAX_WAIT_PAYLOAD_BYTES || content_length.is_some_and(|old| old != length) {
                return None;
            }
            content_length = Some(length);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            // No decompression is needed/allowed for this local JSON endpoint.
            if chunked || !value.trim().eq_ignore_ascii_case("chunked") {
                return None;
            }
            chunked = true;
        }
    }
    let mut body = Vec::new();
    if chunked {
        if content_length.is_some() {
            return None;
        }
        budget = MAX_HTTP_HEADER_BYTES;
        loop {
            let line = http_line(&mut reader, &mut budget)?;
            let size = std::str::from_utf8(&line).ok()?.split(';').next()?.trim();
            let size = usize::from_str_radix(size, 16).ok()?;
            if size == 0 {
                // Consume bounded trailers, including the final empty line.
                while !http_line(&mut reader, &mut budget)?.is_empty() {}
                break;
            }
            let end = body.len().checked_add(size)?;
            if end > MAX_WAIT_PAYLOAD_BYTES {
                return None;
            }
            let start = body.len();
            body.resize(end, 0);
            reader.read_exact(&mut body[start..]).ok()?;
            let mut crlf = [0; 2];
            reader.read_exact(&mut crlf).ok()?;
            if crlf != *b"\r\n" {
                return None;
            }
        }
    } else if let Some(length) = content_length {
        reader.take(length as u64).read_to_end(&mut body).ok()?;
        if body.len() != length {
            return None;
        }
    } else {
        reader
            .take(MAX_WAIT_PAYLOAD_BYTES as u64 + 1)
            .read_to_end(&mut body)
            .ok()?;
        if body.len() > MAX_WAIT_PAYLOAD_BYTES {
            return None;
        }
    }
    Some(body)
}

fn plugin_event_allowed(body: &[u8]) -> bool {
    if body.len() > MAX_PAYLOAD_BYTES {
        return false;
    }
    let Ok(body) = serde_json::from_slice::<serde_json::Value>(body) else {
        return false;
    };
    matches!(
        body.get("hook_event_name")
            .and_then(serde_json::Value::as_str),
        Some(
            "SessionStart"
                | "UserPromptSubmit"
                | "PreToolUse"
                | "PostToolUse"
                | "PostToolUseFailure"
                | "PreCompact"
                | "PostCompact"
                | "Notification"
                | "Stop"
                | "SessionEnd"
        )
    )
}

fn parse_fast_args<I, S>(args: I) -> Option<FastHookArgs>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut args = args.into_iter();
    let mut data_dir: Option<PathBuf> = None;
    let mut saw_hook = false;
    let mut provider: Option<String> = None;
    let mut payload_arg: Option<Vec<u8>> = None;
    let mut wait = false;
    let mut plugin_hooks = false;
    let mut timeout_secs = None;

    while let Some(arg) = args.next() {
        let arg = arg.as_ref();
        if !saw_hook {
            if arg == "--data-dir" {
                let val = args.next()?.as_ref().to_os_string();
                if val.is_empty() {
                    return None;
                }
                data_dir = Some(PathBuf::from(val));
            } else if let Some(val) = strip_data_dir_eq(arg) {
                if val.as_os_str().is_empty() {
                    return None;
                }
                data_dir = Some(val);
            } else if arg == "hook" {
                saw_hook = true;
            } else {
                return None;
            }
        } else if arg == "-h" || arg == "--help" {
            // Let Clap render help output normally.
            return None;
        } else if arg == "--data-dir" {
            let val = args.next()?.as_ref().to_os_string();
            if val.is_empty() {
                return None;
            }
            data_dir = Some(PathBuf::from(val));
        } else if let Some(val) = strip_data_dir_eq(arg) {
            if val.as_os_str().is_empty() {
                return None;
            }
            data_dir = Some(val);
        } else if arg == "--wait" {
            wait = true;
        } else if arg == "--plugin-hooks" {
            plugin_hooks = true;
        } else if arg == "--timeout-secs" {
            timeout_secs = Some(
                args.next()?
                    .as_ref()
                    .to_str()?
                    .parse::<u64>()
                    .ok()?
                    .clamp(1, 115),
            );
        } else if let Some(value) = arg.to_str().and_then(|s| s.strip_prefix("--timeout-secs=")) {
            timeout_secs = Some(value.parse::<u64>().ok()?.clamp(1, 115));
        } else if arg.to_str().is_some_and(|s| s.starts_with('-')) {
            // Unknown flag (e.g. `--url`): defer to Clap.
            return None;
        } else if provider.is_none() {
            let s = arg.to_str()?;
            if s.is_empty()
                || s.len() > u8::MAX as usize
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            {
                return None;
            }
            provider = Some(s.to_string());
        } else if payload_arg.is_none() {
            let s = arg.to_str()?;
            payload_arg = Some(s.as_bytes().to_vec());
        } else {
            // Unexpected extra argument: defer to Clap.
            return None;
        }
    }

    if !saw_hook || (timeout_secs.is_some() && !wait) {
        return None;
    }
    Some(FastHookArgs {
        data_dir,
        provider: provider?,
        payload_arg,
        wait,
        plugin_hooks,
        timeout_secs: timeout_secs.unwrap_or(110),
    })
}

fn strip_data_dir_eq(arg: &OsStr) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        arg.as_bytes()
            .strip_prefix(b"--data-dir=")
            .map(|rest| PathBuf::from(OsStr::from_bytes(rest)))
    }
    #[cfg(not(unix))]
    {
        arg.to_str()
            .and_then(|s| s.strip_prefix("--data-dir="))
            .map(PathBuf::from)
    }
}

fn resolve_data_dir(cli_dir: Option<PathBuf>) -> PathBuf {
    if let Some(dir) = cli_dir {
        return dir;
    }
    if let Ok(custom) = std::env::var("LIAN_DATA_DIR") {
        if !custom.trim().is_empty() {
            return PathBuf::from(custom);
        }
    }
    if let Some(home) = dirs::home_dir() {
        return home.join(".lian");
    }
    PathBuf::from(".lian")
}

fn read_plugin_payload(payload_arg: Option<Vec<u8>>) -> Option<Vec<u8>> {
    let mut body = if let Some(body) = payload_arg {
        body
    } else {
        let stdin = std::io::stdin();
        if stdin.is_terminal() {
            return Some(b"{}".to_vec());
        }
        let mut body = Vec::with_capacity(4096);
        stdin
            .take(MAX_PAYLOAD_BYTES as u64 + 1)
            .read_to_end(&mut body)
            .ok()?;
        body
    };
    if body.len() > MAX_PAYLOAD_BYTES {
        return None;
    }
    if body.iter().all(|byte| byte.is_ascii_whitespace()) {
        body.clear();
        body.extend_from_slice(b"{}");
    }
    Some(body)
}

fn read_payload(payload_arg: Option<Vec<u8>>) -> Vec<u8> {
    let mut buf = if let Some(mut arg_bytes) = payload_arg {
        if arg_bytes.len() > MAX_PAYLOAD_BYTES {
            arg_bytes.truncate(MAX_PAYLOAD_BYTES);
        }
        arg_bytes
    } else {
        let stdin = std::io::stdin();
        if stdin.is_terminal() {
            return b"{}".to_vec();
        }
        let mut out = Vec::with_capacity(4096);
        let _ = stdin.take(MAX_PAYLOAD_BYTES as u64).read_to_end(&mut out);
        out
    };

    if buf.iter().all(|b| b.is_ascii_whitespace()) {
        buf.clear();
        buf.extend_from_slice(b"{}");
    }
    buf
}

fn remaining_timeout(deadline: Instant) -> Option<Duration> {
    let now = Instant::now();
    if now >= deadline {
        return None;
    }
    Some((deadline - now).min(Duration::from_millis(OP_TIMEOUT_MS)))
}

#[cfg(unix)]
fn send_via_unix(
    sock_path: &Path,
    provider: &str,
    token: &str,
    body: &[u8],
    deadline: Instant,
    await_ack: bool,
) -> bool {
    use std::os::unix::net::UnixStream;

    let prov = provider.as_bytes();
    let tok = token.as_bytes();
    if prov.len() > u8::MAX as usize || tok.len() > u8::MAX as usize {
        return false;
    }
    let frame_len = 1 + prov.len() + 1 + tok.len() + body.len();
    if frame_len > MAX_IPC_FRAME_BYTES {
        return false;
    }

    let Some(timeout) = remaining_timeout(deadline) else {
        return false;
    };
    let Ok(mut stream) = UnixStream::connect(sock_path) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(timeout));
    let _ = stream.set_read_timeout(Some(timeout));

    let mut frame = Vec::with_capacity(4 + frame_len);
    frame.extend_from_slice(&(frame_len as u32).to_le_bytes());
    frame.push(prov.len() as u8);
    frame.extend_from_slice(prov);
    frame.push(tok.len() as u8);
    frame.extend_from_slice(tok);
    frame.extend_from_slice(body);

    if stream.write_all(&frame).is_err() {
        return false;
    }
    if await_ack {
        if let Some(read_to) = remaining_timeout(deadline) {
            let _ = stream.set_read_timeout(Some(read_to));
            let mut ack = [0u8; 1];
            let _ = stream.read_exact(&mut ack);
        }
    }
    true
}

fn resolve_tcp_addr(host: &str, port: u16) -> SocketAddr {
    let stripped = host.trim().trim_matches(['[', ']']);
    let ip = if stripped.is_empty() || stripped == "0.0.0.0" {
        IpAddr::V4(Ipv4Addr::LOCALHOST)
    } else if stripped == "::" || stripped == "::1" {
        IpAddr::V6(Ipv6Addr::LOCALHOST)
    } else {
        match stripped.parse::<IpAddr>() {
            Ok(IpAddr::V4(v4)) if v4.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
            Ok(IpAddr::V6(v6)) if v6.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
            Ok(ip) => ip,
            Err(_) => IpAddr::V4(Ipv4Addr::LOCALHOST),
        }
    };
    SocketAddr::new(ip, port)
}

/// Permissions never resolve hostnames or leave the local loopback interface.
fn permission_tcp_addr(host: &str, port: u16) -> Option<SocketAddr> {
    let host = host.trim().trim_matches(['[', ']']);
    if !host.is_empty() {
        host.parse::<IpAddr>().ok()?;
    }
    let addr = resolve_tcp_addr(host, port);
    addr.ip().is_loopback().then_some(addr)
}

fn send_via_tcp(
    host: &str,
    port: u16,
    provider: &str,
    token: &str,
    body: &[u8],
    deadline: Instant,
) {
    if port == 0 {
        return;
    }
    let Some(connect_to) = remaining_timeout(deadline) else {
        return;
    };
    let addr = resolve_tcp_addr(host, port);
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, connect_to) else {
        return;
    };
    let _ = stream.set_nodelay(true);

    let Some(write_to) = remaining_timeout(deadline) else {
        return;
    };
    let _ = stream.set_write_timeout(Some(write_to));
    let _ = stream.set_read_timeout(Some(write_to));

    let host_header = match addr {
        SocketAddr::V4(v4) => format!("{}:{}", v4.ip(), v4.port()),
        SocketAddr::V6(v6) => format!("[{}]:{}", v6.ip(), v6.port()),
    };
    let header = format!(
        "POST /v1/hooks/{provider} HTTP/1.1\r\n\
         Host: {host_header}\r\n\
         Authorization: Bearer {token}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    let mut req = Vec::with_capacity(header.len() + body.len());
    req.extend_from_slice(header.as_bytes());
    req.extend_from_slice(body);

    if stream.write_all(&req).is_err() {
        return;
    }
    if let Some(read_to) = remaining_timeout(deadline) {
        let _ = stream.set_read_timeout(Some(read_to));
        let mut resp = [0u8; 128];
        let _ = stream.read(&mut resp);
    }
}

/// Tiny zero-serde scanner extracting `host`, `port`, `token`, and optional `ipc_path`
/// from `<data_dir>/daemon.json`.
fn parse_daemon_json(bytes: &[u8]) -> Option<FastDaemonInfo> {
    let mut s = JsonScanner { b: bytes, i: 0 };
    s.skip_ws();
    if s.next() != Some(b'{') {
        return None;
    }

    let mut host: Option<String> = None;
    let mut port: Option<u16> = None;
    let mut token: Option<String> = None;
    let mut ipc_path: Option<String> = None;

    loop {
        s.skip_ws();
        match s.peek()? {
            b'}' => break,
            b',' => {
                s.next();
                continue;
            }
            _ => {}
        }

        let key = s.parse_string()?;
        s.skip_ws();
        if s.next() != Some(b':') {
            return None;
        }
        s.skip_ws();

        match key.as_str() {
            "host" => {
                if s.peek() == Some(b'"') {
                    host = s.parse_string();
                } else {
                    s.skip_value()?;
                }
            }
            "port" => {
                port = s.parse_u16();
            }
            "token" => {
                if s.peek() == Some(b'"') {
                    token = s.parse_string();
                } else {
                    s.skip_value()?;
                }
            }
            "ipc_path" => {
                if s.peek() == Some(b'"') {
                    ipc_path = s.parse_string();
                } else {
                    s.skip_value()?;
                }
            }
            _ => {
                s.skip_value()?;
            }
        }
    }

    Some(FastDaemonInfo {
        host: host.unwrap_or_default(),
        port: port?,
        token: token.unwrap_or_default(),
        ipc_path,
    })
}

struct JsonScanner<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> JsonScanner<'a> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let ch = self.b.get(self.i).copied()?;
        self.i += 1;
        Some(ch)
    }

    fn skip_ws(&mut self) {
        while let Some(c) = self.peek() {
            if matches!(c, b' ' | b'\t' | b'\r' | b'\n') {
                self.i += 1;
            } else {
                break;
            }
        }
    }

    fn parse_string(&mut self) -> Option<String> {
        if self.next() != Some(b'"') {
            return None;
        }
        let mut out = Vec::with_capacity(64);
        while let Some(c) = self.next() {
            match c {
                b'"' => return String::from_utf8(out).ok(),
                b'\\' => {
                    let esc = self.next()?;
                    match esc {
                        b'"' => out.push(b'"'),
                        b'\\' => out.push(b'\\'),
                        b'/' => out.push(b'/'),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0c),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let hex = self.b.get(self.i..self.i + 4)?;
                            self.i += 4;
                            let hex_str = std::str::from_utf8(hex).ok()?;
                            let code = u32::from_str_radix(hex_str, 16).ok()?;
                            if let Some(ch) = char::from_u32(code) {
                                let mut tmp = [0u8; 4];
                                out.extend_from_slice(ch.encode_utf8(&mut tmp).as_bytes());
                            }
                        }
                        other => out.push(other),
                    }
                }
                other => out.push(other),
            }
        }
        None
    }

    fn skip_string(&mut self) -> Option<()> {
        if self.next() != Some(b'"') {
            return None;
        }
        while let Some(c) = self.next() {
            match c {
                b'"' => return Some(()),
                b'\\' => {
                    self.next()?;
                }
                _ => {}
            }
        }
        None
    }

    fn parse_u16(&mut self) -> Option<u16> {
        let mut val: u32 = 0;
        let mut digits = 0usize;
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                val = val * 10 + (c - b'0') as u32;
                if val > u16::MAX as u32 {
                    return None;
                }
                digits += 1;
                self.i += 1;
            } else {
                break;
            }
        }
        (digits > 0).then_some(val as u16)
    }

    fn skip_value(&mut self) -> Option<()> {
        self.skip_ws();
        match self.peek()? {
            b'"' => self.skip_string(),
            b'{' | b'[' => {
                let mut depth = 0usize;
                while let Some(c) = self.peek() {
                    match c {
                        b'"' => self.skip_string()?,
                        b'{' | b'[' => {
                            depth += 1;
                            self.i += 1;
                        }
                        b'}' | b']' => {
                            self.i += 1;
                            depth = depth.saturating_sub(1);
                            if depth == 0 {
                                return Some(());
                            }
                        }
                        _ => {
                            self.i += 1;
                        }
                    }
                }
                None
            }
            _ => {
                while let Some(c) = self.peek() {
                    if matches!(c, b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n') {
                        break;
                    }
                    self.i += 1;
                }
                Some(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_hooks_accept_only_ordinary_events() {
        assert!(plugin_event_allowed(br#"{"hook_event_name":"Stop"}"#));
        let mut oversized = br#"{"hook_event_name":"SessionStart"}"#.to_vec();
        oversized.resize(MAX_PAYLOAD_BYTES, b' ');
        oversized.push(b'X');
        assert!(!plugin_event_allowed(&oversized));
        assert!(read_plugin_payload(Some(oversized)).is_none());
        for body in [
            br#"{"hook_event_name":"PermissionRequest"}"#.as_slice(),
            br#"{"hook_event_name":"Unknown"}"#,
            br#"{"event":"PermissionRequest"}"#,
            b"{}",
            b"[]",
            b"invalid",
        ] {
            assert!(!plugin_event_allowed(body));
        }
    }

    #[test]
    fn permission_addresses_stay_on_loopback() {
        for (host, expected) in [
            ("", "127.0.0.1"),
            ("0.0.0.0", "127.0.0.1"),
            ("127.0.0.1", "127.0.0.1"),
            ("127.0.0.2", "127.0.0.2"),
            ("::", "::1"),
            ("[::]", "::1"),
            ("::1", "::1"),
            ("[::1]", "::1"),
        ] {
            let addr = permission_tcp_addr(host, 47291).unwrap();
            assert_eq!(addr.ip(), expected.parse::<IpAddr>().unwrap(), "{host}");
            assert_eq!(addr.port(), 47291);
        }
        for host in [
            "localhost",
            "daemon.example",
            "192.0.2.1",
            "2001:db8::1",
            "[::ffff:192.0.2.1]",
        ] {
            assert!(permission_tcp_addr(host, 47291).is_none(), "{host}");
        }
    }
}
