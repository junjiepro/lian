use std::fmt::Write as _;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use lian_core::data_dir;

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    let mut hex = String::with_capacity(64);
    for b in digest.as_ref() {
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

const KEYCHAIN_SERVICE: &str = "dev.lian.liand";

/// Restrict a directory to owner-only (`0o700` on Unix).
pub fn harden_dir_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

/// Restrict a file to owner-only read/write (`0o600` on Unix).
pub fn harden_file_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if path.exists() {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

/// Atomically write sensitive file contents with owner-only (`0o600` on Unix) permissions
/// from creation (zero TOCTOU window).
pub fn write_secret_file(path: &Path, content: &[u8]) -> std::io::Result<()> {
    write_private_file(path, content, true)
}

/// Repository handoffs are private files, but must not chmod the user's repository.
pub fn write_handoff_file(path: &Path, content: &[u8]) -> std::io::Result<()> {
    write_private_file(path, content, false)
}

fn write_private_file(path: &Path, content: &[u8], private_parent: bool) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
        if private_parent {
            harden_dir_permissions(parent);
        }
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("secret");
    let tmp_name = format!(".{file_name}.tmp.{}", uuid::Uuid::new_v4().simple());
    let tmp_path = match path.parent() {
        Some(parent) => parent.join(tmp_name),
        None => PathBuf::from(tmp_name),
    };

    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    // create_new never follows a pre-existing symlink, and failure must not unlink
    // a file owned by another writer. Only clean up after we created our own temp file.
    let mut file = opts.open(&tmp_path)?;
    let write_res = (|| -> std::io::Result<()> {
        file.write_all(content)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp_path, path)?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
    }
    write_res
}

/// SecretStore backed by OS Keychain where available, with an owner-only (`0o600`)
/// local file fallback for headless servers without a desktop keyring daemon.
pub struct SecretStore {
    secrets_dir: PathBuf,
    account_scope: String,
    legacy_keychain_reads: bool,
}

impl SecretStore {
    pub fn open() -> Self {
        let data_dir = data_dir();
        let default_dir = dirs::home_dir()
            .map(|home| home.join(".lian"))
            .unwrap_or_else(|| PathBuf::from(".lian"));
        let legacy_keychain_reads = data_dir == default_dir;
        // Hash the full path losslessly; no secret or user path appears in account names.
        let full_path = std::path::absolute(&data_dir).unwrap_or_else(|_| data_dir.clone());
        let digest = sha256_hex(full_path.as_os_str().as_encoded_bytes());
        let dir = data_dir.join("secrets");
        let _ = std::fs::create_dir_all(&dir);
        harden_dir_permissions(&dir);
        Self {
            secrets_dir: dir,
            account_scope: digest[..12].to_string(),
            legacy_keychain_reads,
        }
    }

    pub fn get(&self, key: &str) -> Option<String> {
        if let Some(v) = keychain_get(&self.account_name(key)) {
            return Some(v);
        }
        let path = self.file_path(key);
        std::fs::read_to_string(&path)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                // Read-only compatibility for the default install, never isolated instances.
                self.legacy_keychain_reads
                    .then(|| keychain_get(key))
                    .flatten()
            })
    }

    pub fn set(&self, key: &str, value: &str) {
        if keychain_set(&self.account_name(key), value) {
            // Remove plaintext fallback file if keychain succeeded.
            let _ = std::fs::remove_file(self.file_path(key));
            return;
        }
        let path = self.file_path(key);
        let _ = write_secret_file(&path, value.as_bytes());
    }

    pub fn delete(&self, key: &str) {
        keychain_delete(&self.account_name(key));
        if self.legacy_keychain_reads {
            // An explicit delete must not resurrect an old default-install credential.
            keychain_delete(key);
        }
        let _ = std::fs::remove_file(self.file_path(key));
    }

    fn account_name(&self, key: &str) -> String {
        format!("{}:{key}", self.account_scope)
    }

    fn file_path(&self, key: &str) -> PathBuf {
        let safe: String = key
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        self.secrets_dir.join(format!("{safe}.secret"))
    }
}

fn keychain_disabled() -> bool {
    std::env::var("LIAN_NO_KEYCHAIN")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

#[cfg(target_os = "macos")]
fn keychain_get(key: &str) -> Option<String> {
    if keychain_disabled() {
        return None;
    }
    let out = Command::new("security")
        .args([
            "find-generic-password",
            "-s",
            KEYCHAIN_SERVICE,
            "-a",
            key,
            "-w",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if val.is_empty() {
        None
    } else {
        Some(val)
    }
}

#[cfg(target_os = "macos")]
fn escape_security_arg(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            other => out.push(other),
        }
    }
    out
}

#[cfg(target_os = "macos")]
fn keychain_set(key: &str, value: &str) -> bool {
    if keychain_disabled() || key.contains(['\n', '\r']) || value.contains(['\n', '\r']) {
        return false;
    }
    let Ok(mut child) = Command::new("security")
        .arg("-i")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let cmd = format!(
        "add-generic-password -U -s \"{}\" -a \"{}\" -w \"{}\"\n",
        escape_security_arg(KEYCHAIN_SERVICE),
        escape_security_arg(key),
        escape_security_arg(value),
    );
    if let Some(mut stdin) = child.stdin.take() {
        if stdin.write_all(cmd.as_bytes()).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
    }
    child.wait().map(|s| s.success()).unwrap_or(false)
}

#[cfg(target_os = "macos")]
fn keychain_delete(key: &str) {
    if keychain_disabled() {
        return;
    }
    let _ = Command::new("security")
        .args(["delete-generic-password", "-s", KEYCHAIN_SERVICE, "-a", key])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(target_os = "linux")]
fn keychain_get(key: &str) -> Option<String> {
    if keychain_disabled() || std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        return None;
    }
    let out = Command::new("secret-tool")
        .args(["lookup", "service", KEYCHAIN_SERVICE, "account", key])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if val.is_empty() {
        None
    } else {
        Some(val)
    }
}

#[cfg(target_os = "linux")]
fn keychain_set(key: &str, value: &str) -> bool {
    if keychain_disabled() || std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        return false;
    }
    use std::io::Write;
    let Ok(mut child) = Command::new("secret-tool")
        .args([
            "store",
            "--label",
            &format!("Lian {key}"),
            "service",
            KEYCHAIN_SERVICE,
            "account",
            key,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(value.as_bytes());
    }
    child.wait().map(|s| s.success()).unwrap_or(false)
}

#[cfg(target_os = "linux")]
fn keychain_delete(key: &str) {
    if keychain_disabled() || std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        return;
    }
    let _ = Command::new("secret-tool")
        .args(["clear", "service", KEYCHAIN_SERVICE, "account", key])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn keychain_get(_key: &str) -> Option<String> {
    None
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn keychain_set(_key: &str, _value: &str) -> bool {
    false
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn keychain_delete(_key: &str) {}
