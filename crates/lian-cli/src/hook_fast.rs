//! Pre-Tokio, zero-copy synchronous fast path for `lian hook <provider>`.
//!
//! Runs on line 1 of `main()` before Clap, Tokio, reqwest, or serde_json are touched.
//! Total timeout budget is <= 200ms and failures always exit `0` silently so coding
//! agents (Claude Code, Codex, Orca) are never blocked when `liand` is offline.

use std::ffi::OsStr;
use std::io::{IsTerminal, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

const MAX_PAYLOAD_BYTES: usize = 256 * 1024; // 256 KiB
#[cfg(unix)]
const MAX_IPC_FRAME_BYTES: usize = 256 * 1024; // Matches liand/src/ipc.rs
const TOTAL_BUDGET_MS: u64 = 200;
const OP_TIMEOUT_MS: u64 = 150;

struct FastHookArgs {
    data_dir: Option<PathBuf>,
    provider: String,
    payload_arg: Option<Vec<u8>>,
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
    let args = parse_fast_args()?;
    let deadline = Instant::now() + Duration::from_millis(TOTAL_BUDGET_MS);

    let data_dir = resolve_data_dir(args.data_dir);
    let info_bytes = match std::fs::read(data_dir.join("daemon.json")) {
        Ok(b) => b,
        Err(_) => return Some(ExitCode::SUCCESS),
    };
    let Some(info) = parse_daemon_json(&info_bytes) else {
        return Some(ExitCode::SUCCESS);
    };

    let body = read_payload(args.payload_arg);

    #[cfg(unix)]
    {
        let sock_path = info
            .ipc_path
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| data_dir.join("liand.sock"));

        if send_via_unix(&sock_path, &args.provider, &info.token, &body, deadline) {
            return Some(ExitCode::SUCCESS);
        }
    }

    send_via_tcp(
        &info.host,
        info.port,
        &args.provider,
        &info.token,
        &body,
        deadline,
    );
    Some(ExitCode::SUCCESS)
}

fn parse_fast_args() -> Option<FastHookArgs> {
    let mut args = std::env::args_os().skip(1);
    let mut data_dir: Option<PathBuf> = None;
    let mut saw_hook = false;
    let mut provider: Option<String> = None;
    let mut payload_arg: Option<Vec<u8>> = None;

    while let Some(arg) = args.next() {
        if !saw_hook {
            if arg == "--data-dir" {
                let val = args.next()?;
                if val.is_empty() {
                    return None;
                }
                data_dir = Some(PathBuf::from(val));
            } else if let Some(val) = strip_data_dir_eq(&arg) {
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
            let val = args.next()?;
            if val.is_empty() {
                return None;
            }
            data_dir = Some(PathBuf::from(val));
        } else if let Some(val) = strip_data_dir_eq(&arg) {
            if val.as_os_str().is_empty() {
                return None;
            }
            data_dir = Some(val);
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

    if !saw_hook {
        return None;
    }
    Some(FastHookArgs {
        data_dir,
        provider: provider?,
        payload_arg,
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
    if let Some(read_to) = remaining_timeout(deadline) {
        let _ = stream.set_read_timeout(Some(read_to));
        let mut ack = [0u8; 1];
        let _ = stream.read_exact(&mut ack);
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
