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
        self.read_file_secret(key, &path)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                // Read-only compatibility for the default install, never isolated instances.
                self.legacy_keychain_reads
                    .then(|| keychain_get(key))
                    .flatten()
            })
    }

    pub fn try_set(&self, key: &str, value: &str) -> std::io::Result<()> {
        #[cfg(windows)]
        {
            // Never fall back to plaintext on Windows, even without a keyring.
            let encrypted = dpapi::protect(value.as_bytes(), self.account_name(key).as_bytes())?;
            let mut blob = DPAPI_FILE_PREFIX.to_vec();
            blob.extend_from_slice(&encrypted);
            return write_secret_file(&self.file_path(key), &blob);
        }
        #[cfg(not(windows))]
        {
            if keychain_set(&self.account_name(key), value) {
                // This cleanup is permitted only after the new write succeeded.
                match std::fs::remove_file(self.file_path(key)) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        tracing::warn!("Failed to remove legacy secret file `{key}`: {error}")
                    }
                }
                return Ok(());
            }
            write_secret_file(&self.file_path(key), value.as_bytes())
        }
    }

    fn read_file_secret(&self, key: &str, path: &Path) -> Option<String> {
        #[cfg(windows)]
        {
            let bytes = std::fs::read(path).ok()?;
            if let Some(encrypted) = bytes.strip_prefix(DPAPI_FILE_PREFIX) {
                let decrypted =
                    dpapi::unprotect(encrypted, self.account_name(key).as_bytes()).ok()?;
                return String::from_utf8(decrypted).ok();
            }
            // Old Windows installations used plaintext. Atomically replace it
            // only after DPAPI encryption and persistence both succeed.
            let legacy = String::from_utf8(bytes).ok()?;
            if let Err(error) = self.try_set(key, &legacy) {
                tracing::warn!("Failed to migrate legacy Windows secret `{key}`: {error}");
            }
            Some(legacy)
        }
        #[cfg(not(windows))]
        {
            let _ = key;
            std::fs::read_to_string(path).ok()
        }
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
        if stdin.write_all(value.as_bytes()).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
    } else {
        let _ = child.kill();
        let _ = child.wait();
        return false;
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

#[cfg(windows)]
const DPAPI_FILE_PREFIX: &[u8] = b"LIAN-DPAPI\0";

/// User-scoped Windows Data Protection API. No external process, machine-wide
/// key, UI prompt, or additional dependency is involved.
#[cfg(windows)]
mod dpapi {
    use std::ffi::c_void;
    use std::io;
    use std::ptr;

    #[repr(C)]
    struct DataBlob {
        len: u32,
        data: *mut u8,
    }

    #[link(name = "crypt32")]
    extern "system" {
        fn CryptProtectData(
            input: *const DataBlob,
            description: *const u16,
            entropy: *const DataBlob,
            reserved: *mut c_void,
            prompt: *const c_void,
            flags: u32,
            output: *mut DataBlob,
        ) -> i32;
        fn CryptUnprotectData(
            input: *const DataBlob,
            description: *mut *mut u16,
            entropy: *const DataBlob,
            reserved: *mut c_void,
            prompt: *const c_void,
            flags: u32,
            output: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(memory: *mut c_void) -> *mut c_void;
    }

    struct OutputBlob(DataBlob);
    impl Drop for OutputBlob {
        fn drop(&mut self) {
            if !self.0.data.is_null() {
                unsafe {
                    // Clear decrypted output before returning its allocation to Windows.
                    for index in 0..self.0.len as usize {
                        ptr::write_volatile(self.0.data.add(index), 0);
                    }
                    LocalFree(self.0.data.cast());
                }
            }
        }
    }

    fn transform(bytes: &[u8], entropy: &[u8], encrypt: bool) -> io::Result<Vec<u8>> {
        let blob = |bytes: &[u8]| -> io::Result<DataBlob> {
            Ok(DataBlob {
                len: u32::try_from(bytes.len()).map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidInput, "DPAPI input is too large")
                })?,
                data: bytes.as_ptr().cast_mut(),
            })
        };
        let input = blob(bytes)?;
        let entropy = blob(entropy)?;
        let mut output = OutputBlob(DataBlob {
            len: 0,
            data: ptr::null_mut(),
        });
        let ok = unsafe {
            const CRYPTPROTECT_UI_FORBIDDEN: u32 = 1;
            if encrypt {
                CryptProtectData(
                    &input,
                    ptr::null(),
                    &entropy,
                    ptr::null_mut(),
                    ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output.0,
                )
            } else {
                CryptUnprotectData(
                    &input,
                    ptr::null_mut(),
                    &entropy,
                    ptr::null_mut(),
                    ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output.0,
                )
            }
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        if output.0.len == 0 {
            return Ok(Vec::new());
        }
        if output.0.data.is_null() {
            return Err(io::Error::other("DPAPI returned an invalid output blob"));
        }
        Ok(unsafe { std::slice::from_raw_parts(output.0.data, output.0.len as usize) }.to_vec())
    }

    pub(super) fn protect(bytes: &[u8], entropy: &[u8]) -> io::Result<Vec<u8>> {
        transform(bytes, entropy, true)
    }

    pub(super) fn unprotect(bytes: &[u8], entropy: &[u8]) -> io::Result<Vec<u8>> {
        transform(bytes, entropy, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_secret_write_preserves_existing_plaintext() {
        let root = std::env::temp_dir().join(format!("lian-secret-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let store = SecretStore {
            secrets_dir: root.clone(),
            account_scope: "test".into(),
            legacy_keychain_reads: false,
        };
        let path = store.file_path("legacy");
        // A non-file destination makes atomic persistence fail on every OS.
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("legacy-plaintext"), b"keep me").unwrap();
        assert!(write_secret_file(&path, b"replacement").is_err());
        assert_eq!(
            std::fs::read(path.join("legacy-plaintext")).unwrap(),
            b"keep me"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn windows_dpapi_round_trip_and_legacy_migration() {
        let encrypted = dpapi::protect(b"secret", b"account").unwrap();
        assert_ne!(encrypted, b"secret");
        assert_eq!(dpapi::unprotect(&encrypted, b"account").unwrap(), b"secret");
        assert!(dpapi::unprotect(&encrypted, b"other account").is_err());
        let root = std::env::temp_dir().join(format!("lian-dpapi-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let store = SecretStore {
            secrets_dir: root.clone(),
            account_scope: "test".into(),
            legacy_keychain_reads: false,
        };
        std::fs::write(store.file_path("key"), b"legacy secret").unwrap();
        assert_eq!(store.get("key").as_deref(), Some("legacy secret"));
        assert!(std::fs::read(store.file_path("key"))
            .unwrap()
            .starts_with(DPAPI_FILE_PREFIX));
        store.try_set("key", "new secret").unwrap();
        assert_eq!(store.get("key").as_deref(), Some("new secret"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
