pub mod board;
pub mod cloud;
pub mod context;
pub mod mesh;
pub mod plugin;
pub mod redact;
pub mod rpc;
pub mod source;
pub mod space;
pub mod task;

pub use board::*;
pub use cloud::*;
pub use context::*;
pub use mesh::*;
pub use plugin::*;
pub use redact::*;
pub use rpc::*;
pub use source::*;
pub use space::*;
pub use task::*;

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub const DEFAULT_PORT: u16 = 47291;
pub const DISCOVERY_PORT: u16 = 47292;

/// Current Unix timestamp in milliseconds.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Cross-platform Lian data directory (`LIAN_DATA_DIR`, or `~/.lian`).
pub fn data_dir() -> PathBuf {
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

pub fn daemon_info_path() -> PathBuf {
    data_dir().join("daemon.json")
}

pub fn ipc_socket_path() -> PathBuf {
    data_dir().join("liand.sock")
}

pub fn db_path() -> PathBuf {
    data_dir().join("lian.db")
}

/// Constant-time string comparison for bearer tokens and secrets.
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn plugins_dir() -> PathBuf {
    data_dir().join("plugins")
}

pub fn spaces_dir() -> PathBuf {
    data_dir().join("spaces")
}

pub fn capsules_dir() -> PathBuf {
    data_dir().join("capsules")
}

/// Resolve the Local Web static bundle directory (LIAN_WEB_DIR -> ~/.lian/web -> <exe_dir>/web).
pub fn resolve_web_dir() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("LIAN_WEB_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.join("index.html").is_file() {
                return Some(p);
            }
        }
    }
    let user_web = data_dir().join("web");
    if user_web.join("index.html").is_file() {
        return Some(user_web);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join("web");
            if sibling.join("index.html").is_file() {
                return Some(sibling);
            }
        }
    }
    // Dev convenience: check packaged NSH web output directories when running inside the workspace
    for candidate in [
        "app/.nsh/out/Lian",
        "app/.nsh/out/web/Lian",
        "app/.nsh/out/web",
    ] {
        let dev_web = PathBuf::from(candidate);
        if dev_web.join("index.html").is_file() {
            return Some(dev_web);
        }
    }
    None
}

/// Canonical Rust target triple for update manifests & diagnostics.
pub fn current_target_triple() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        ("windows", "x86_64") => "x86_64-pc-windows-msvc",
        ("windows", "aarch64") => "aarch64-pc-windows-msvc",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        _ => "unknown",
    }
}
