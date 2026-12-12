use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result};
use base64::Engine;
use ed25519_dalek::{Signature, VerifyingKey};
use lian_core::{current_target_triple, DaemonInfo};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

/// Official Lian release Ed25519 public key (32-byte raw key, standard Base64).
// Replace with official release signing key before tagging v0.2.0.
pub const OFFICIAL_RELEASE_PUBKEY: &str = "lGV85UKzNbfG2ZmOaW4m4BbrV0Vl5WFhLrBasy1/sys=";

/// Combined release manifest format (`daemon-manifest.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonUpdateManifest {
    pub version: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub pub_date: Option<String>,
    pub targets: HashMap<String, TargetArtifact>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TargetArtifact {
    pub url: String,
    pub sha256: String,
}

pub struct UpgradeOpts {
    pub base_url: String,
    pub check_only: bool,
    pub version: Option<String>,
    pub repo: Option<String>,
    pub manifest_url: Option<String>,
    pub pubkey: Option<String>,
    pub as_json: bool,
}

/// Signature verification policy resolved from CLI flags, environment, and pinned key.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SignaturePolicy {
    Verify {
        pubkey_b64: String,
        source: &'static str,
    },
    AllowUnsigned,
}

/// Run an upgrade enforcing pinned Ed25519 signature verification by default.
#[allow(dead_code)]
pub async fn run_upgrade(opts: UpgradeOpts) -> Result<()> {
    run_upgrade_with_policy(opts, false).await
}

/// Run an upgrade with an explicit opt-in flag for `--allow-unsigned` (local dev builds only).
#[allow(dead_code)]
pub async fn run_upgrade_with_policy(opts: UpgradeOpts, allow_unsigned: bool) -> Result<()> {
    cleanup_stale_binaries();

    let current_version = env!("CARGO_PKG_VERSION").to_string();
    let target = current_target_triple();

    let manifest_url = resolve_manifest_url(&opts)?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()?;

    let resp = client
        .get(&manifest_url)
        .send()
        .await
        .with_context(|| format!("Failed to fetch update manifest from {manifest_url}"))?;
    if !resp.status().is_success() {
        anyhow::bail!(
            "Update manifest request failed ({}): {}",
            resp.status(),
            manifest_url
        );
    }
    let manifest_bytes = resp.bytes().await?;

    let env_pubkey = std::env::var("LIAN_UPDATE_PUBKEY").ok();
    let signature_verified = match resolve_signature_policy(
        opts.pubkey.as_deref(),
        env_pubkey.as_deref(),
        allow_unsigned,
    ) {
        SignaturePolicy::Verify { pubkey_b64, source } => {
            let sig_url = format!("{manifest_url}.sig");
            let sig_resp = client.get(&sig_url).send().await.with_context(|| {
                format!(
                    "Failed to fetch required manifest signature from {sig_url} \
                     (signed releases are required by default; pass --allow-unsigned only for local dev builds)"
                )
            })?;
            if !sig_resp.status().is_success() {
                anyhow::bail!(
                    "Missing or unreadable release signature at {sig_url} (HTTP {}). \
                     Signed manifests are required by default; pass --pubkey for custom forks \
                     or --allow-unsigned only for local dev builds.",
                    sig_resp.status()
                );
            }
            let sig_text = sig_resp.text().await?;
            verify_ed25519_signature(&pubkey_b64, &manifest_bytes, sig_text.trim()).with_context(
                || {
                    format!(
                        "Manifest signature verification failed using {source} ({sig_url})"
                    )
                },
            )?;
            true
        }
        SignaturePolicy::AllowUnsigned => {
            eprintln!(
                "WARNING: --allow-unsigned is enabled; skipping Ed25519 signature verification for {manifest_url}. \
                 Do not use this option for production upgrades."
            );
            false
        }
    };

    let manifest: DaemonUpdateManifest = serde_json::from_slice(&manifest_bytes)
        .with_context(|| format!("Invalid update manifest JSON from {manifest_url}"))?;

    let latest = manifest.version.trim_start_matches('v').to_string();
    let update_available = compare_semver(&latest, &current_version).is_gt();
    let artifact = manifest.targets.get(target);

    if opts.check_only || !update_available {
        if opts.as_json {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "current_version": current_version,
                    "latest_version": latest,
                    "update_available": update_available,
                    "target": target,
                    "artifact_available": artifact.is_some(),
                    "signature_verified": signature_verified,
                    "manifest_url": manifest_url,
                    "notes": manifest.notes,
                }))?
            );
        } else if update_available {
            println!(
                "Update available: v{} -> v{} ({})",
                current_version, latest, target
            );
            if signature_verified {
                println!("Signature: verified (Ed25519)");
            }
            if !manifest.notes.is_empty() {
                println!("Notes: {}", manifest.notes);
            }
            println!("Run `lian upgrade` without --check to install.");
        } else {
            println!(
                "Lian is up to date (v{}, latest v{}, signature_verified={}).",
                current_version, latest, signature_verified
            );
        }
        return Ok(());
    }

    let artifact = artifact.with_context(|| {
        format!(
            "No binary archive for target `{target}` in manifest v{latest}"
        )
    })?;

    if !opts.as_json {
        println!(
            "Downloading Lian v{} for {}...",
            latest, target
        );
    }

    let archive_bytes = client
        .get(&artifact.url)
        .send()
        .await
        .with_context(|| format!("Failed to download {}", artifact.url))?
        .error_for_status()?
        .bytes()
        .await?;

    // Verify SHA-256 digest
    let actual_sha = sha256_hex(&archive_bytes);
    let expected_sha = artifact.sha256.trim().to_ascii_lowercase();
    if actual_sha != expected_sha {
        anyhow::bail!(
            "SHA-256 mismatch for {}: expected {}, got {}",
            artifact.url,
            expected_sha,
            actual_sha
        );
    }

    let tmp_dir = std::env::temp_dir().join(format!(
        "lian-upgrade-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir)?;

    let archive_name = if artifact.url.ends_with(".zip") {
        "lian-update.zip"
    } else {
        "lian-update.tar.gz"
    };
    let archive_path = tmp_dir.join(archive_name);
    std::fs::write(&archive_path, &archive_bytes)?;

    let extract_dir = tmp_dir.join("extracted");
    std::fs::create_dir_all(&extract_dir)?;
    extract_archive(&archive_path, &extract_dir)?;

    #[cfg(windows)]
    let (liand_name, lian_name) = ("liand.exe", "lian.exe");
    #[cfg(not(windows))]
    let (liand_name, lian_name) = ("liand", "lian");

    let new_liand = find_file_recursive(&extract_dir, liand_name)
        .with_context(|| format!("Downloaded archive missing `{liand_name}`"))?;
    // The packaged TUI also contains lian[.exe]; only liand's sibling is the CLI.
    let archive_root = new_liand.parent().context("Missing daemon archive directory")?;
    let new_lian = archive_root.join(lian_name);
    anyhow::ensure!(new_lian.is_file(), "Downloaded archive missing CLI `{lian_name}` next to `{liand_name}`");

    // Install the native tree before stopping liand or replacing the running CLI.
    // A locked GUI must not interrupt the daemon upgrade or prevent a same-version retry.
    let new_desktop = new_liand.parent().unwrap().join("desktop");
    let desktop_updated = new_desktop.is_dir();
    if desktop_updated {
        if let Err(error) = replace_app_bundle(&new_desktop, &lian_core::data_dir().join("desktop"), "native desktop") {
            let _ = std::fs::remove_dir_all(&tmp_dir);
            return Err(error);
        }
    }

    let new_tui = archive_root.join("tui");
    let tui_updated = new_tui.is_dir();
    if tui_updated {
        if let Err(error) = replace_app_bundle(&new_tui, &lian_core::data_dir().join("tui"), "TUI") {
            let _ = std::fs::remove_dir_all(&tmp_dir);
            return Err(error);
        }
    }

    // Gracefully stop running liand before swapping binaries (use no_proxy for loopback).
    let local_client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(1500))
        .build()?;
    let daemon_info = super::load_daemon_info();
    let matching_daemon = daemon_info
        .as_ref()
        .filter(|info| base_url_matches_daemon(&opts.base_url, info));

    let was_running = local_client
        .get(format!("{}/v1/health", opts.base_url))
        .timeout(Duration::from_millis(1200))
        .send()
        .await
        .map(|r| r.status().is_success())
        .unwrap_or(false);

    if was_running {
        let mut shutdown_req = local_client
            .post(format!("{}/v1/system/shutdown", opts.base_url))
            .timeout(Duration::from_millis(1500));
        if let Some(token) = matching_daemon
            .or(daemon_info.as_ref())
            .map(|info| info.token.as_str())
            .filter(|t| !t.is_empty())
        {
            shutdown_req = shutdown_req.bearer_auth(token);
        }
        let _ = shutdown_req.send().await;

        let expected_pid = matching_daemon.map(|info| info.pid);
        let stopped = wait_for_daemon_shutdown(
            &local_client,
            &opts.base_url,
            expected_pid,
            Duration::from_secs(5),
            Duration::from_millis(50),
        )
        .await;
        if !stopped && !opts.as_json {
            eprintln!(
                "WARNING: liand did not exit cleanly within 5s; proceeding with binary replacement."
            );
        }
    }

    let current_exe = std::env::current_exe()?;
    let bin_dir = current_exe
        .parent()
        .context("Failed to locate current executable directory")?;
    let dest_lian = bin_dir.join(lian_name);
    let dest_liand = bin_dir.join(liand_name);

    atomic_replace_binary(&new_liand, &dest_liand)?;
    atomic_replace_binary(&new_lian, &dest_lian)?;

    // Also update local web bundle if shipped in the archive
    if let Some(new_web) = find_dir_recursive(&extract_dir, "web") {
        let dest_web = lian_core::data_dir().join("web");
        let _ = std::fs::remove_dir_all(&dest_web);
        let _ = copy_dir_recursive(&new_web, &dest_web);
    }

    let _ = std::fs::remove_dir_all(&tmp_dir);

    // Restart liand if it was running previously
    let mut restarted = false;
    if was_running {
        match super::daemon::spawn_and_wait(&dest_liand).await {
            Ok(_) => restarted = true,
            Err(error) => eprintln!("liand restart failed: {error:#}"),
        }
    }

    if opts.as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "ok": true,
                "upgraded_from": current_version,
                "upgraded_to": latest,
                "signature_verified": signature_verified,
                "sha256": actual_sha,
                "daemon_restarted": restarted,
                "desktop_updated": desktop_updated,
                "tui_updated": tui_updated,
            }))?
        );
    } else {
        println!(
            "✓ Upgraded Lian v{} -> v{} (SHA-256 verified{})",
            current_version,
            latest,
            if signature_verified {
                ", Ed25519 verified"
            } else {
                ""
            }
        );
        if was_running {
            if restarted {
                println!("✓ liand restarted and healthy");
            } else {
                println!("! liand was stopped for upgrade; start it with `lian daemon start`");
            }
        }
    }

    Ok(())
}

fn resolve_manifest_url(opts: &UpgradeOpts) -> Result<String> {
    if let Some(u) = opts
        .manifest_url
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        return Ok(u.trim().to_string());
    }
    if let Ok(env_u) = std::env::var("LIAN_UPDATE_MANIFEST_URL") {
        if !env_u.trim().is_empty() {
            return Ok(env_u.trim().to_string());
        }
    }
    let repo = opts
        .repo
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("LIAN_RELEASE_REPO")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_else(|| "junjiepro/lian".to_string());
    if let Some(ver) = opts.version.as_deref().filter(|s| !s.trim().is_empty()) {
        let tag = if ver.starts_with('v') {
            ver.to_string()
        } else {
            format!("v{ver}")
        };
        Ok(format!(
            "https://github.com/{repo}/releases/download/{tag}/daemon-manifest.json"
        ))
    } else {
        Ok(format!(
            "https://github.com/{repo}/releases/latest/download/daemon-manifest.json"
        ))
    }
}

fn resolve_signature_policy(
    cli_pubkey: Option<&str>,
    env_pubkey: Option<&str>,
    allow_unsigned: bool,
) -> SignaturePolicy {
    if allow_unsigned {
        return SignaturePolicy::AllowUnsigned;
    }
    if let Some(pk) = cli_pubkey.map(str::trim).filter(|s| !s.is_empty()) {
        return SignaturePolicy::Verify {
            pubkey_b64: pk.to_string(),
            source: "--pubkey",
        };
    }
    if let Some(pk) = env_pubkey.map(str::trim).filter(|s| !s.is_empty()) {
        return SignaturePolicy::Verify {
            pubkey_b64: pk.to_string(),
            source: "LIAN_UPDATE_PUBKEY",
        };
    }
    SignaturePolicy::Verify {
        pubkey_b64: OFFICIAL_RELEASE_PUBKEY.to_string(),
        source: "pinned official release key",
    }
}

fn parse_verifying_key(pubkey_b64: &str) -> Result<VerifyingKey> {
    let trimmed = pubkey_b64.trim();
    anyhow::ensure!(!trimmed.is_empty(), "Ed25519 public key is empty");
    let pk_bytes = base64::engine::general_purpose::STANDARD
        .decode(trimmed)
        .context("Invalid base64 Ed25519 public key")?;
    let pk_arr: [u8; 32] = pk_bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("Ed25519 public key must be 32 bytes"))?;
    VerifyingKey::from_bytes(&pk_arr).context("Invalid Ed25519 public key point")
}

fn verify_ed25519_signature(pubkey_b64: &str, message: &[u8], sig_b64: &str) -> Result<()> {
    let vk = parse_verifying_key(pubkey_b64)?;

    let sig_trimmed = sig_b64.trim();
    anyhow::ensure!(!sig_trimmed.is_empty(), "Ed25519 signature is empty");
    let sig_bytes = base64::engine::general_purpose::STANDARD
        .decode(sig_trimmed)
        .context("Invalid base64 Ed25519 signature")?;
    let sig_arr: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("Ed25519 signature must be 64 bytes"))?;
    let sig = Signature::from_bytes(&sig_arr);

    vk.verify_strict(message, &sig)
        .context("Ed25519 signature verification failed for update manifest")?;
    Ok(())
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn parse_semver(raw: &str) -> ((u64, u64, u64), Option<&str>) {
    let s = raw.trim();
    let s = s.strip_prefix('v').or_else(|| s.strip_prefix('V')).unwrap_or(s);
    // SemVer 2.0 §10: build metadata MUST be ignored when determining version precedence.
    let without_build = s.split('+').next().unwrap_or("");
    let (core, pre) = match without_build.split_once('-') {
        Some((c, p)) if !p.is_empty() => (c, Some(p)),
        Some((c, _)) => (c, None),
        None => (without_build, None),
    };
    let mut parts = core.split('.').map(|p| p.parse::<u64>().unwrap_or(0));
    let triple = (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    );
    (triple, pre)
}

/// Compare two version strings using full SemVer 2.0 precedence rules:
/// - Strips optional leading `v`/`V` and ignores `+build` metadata.
/// - Compares numeric `major.minor.patch` first.
/// - Any prerelease has lower precedence than the matching release (`0.2.0-rc.1 < 0.2.0`).
/// - Prerelease dot-separated identifiers compare numerically when both are ASCII digits,
///   numeric < non-numeric, and ASCII lexical order when both are non-numeric.
fn compare_semver(a: &str, b: &str) -> Ordering {
    let (core_a, pre_a) = parse_semver(a);
    let (core_b, pre_b) = parse_semver(b);

    match core_a.cmp(&core_b) {
        Ordering::Equal => {}
        ord => return ord,
    }

    match (pre_a, pre_b) {
        (None, None) => Ordering::Equal,
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (Some(pa), Some(pb)) => compare_prerelease(pa, pb),
    }
}

fn compare_prerelease(a: &str, b: &str) -> Ordering {
    let mut ia = a.split('.');
    let mut ib = b.split('.');
    loop {
        match (ia.next(), ib.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(sa), Some(sb)) => {
                let ord = compare_prerelease_ident(sa, sb);
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

fn compare_prerelease_ident(a: &str, b: &str) -> Ordering {
    let is_num = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    match (is_num(a), is_num(b)) {
        (true, true) => {
            let ta = a.trim_start_matches('0');
            let tb = b.trim_start_matches('0');
            ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb))
        }
        // SemVer 2.0 §11.4.3: numeric identifiers always have lower precedence than non-numeric.
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => a.cmp(b),
    }
}

/// Remove leftover `.old.exe` / `.old` binaries from prior self-upgrades.
pub fn cleanup_stale_binaries() {
    if let Ok(current_exe) = std::env::current_exe() {
        if let Some(bin_dir) = current_exe.parent() {
            cleanup_stale_binaries_in(bin_dir);
        }
    }
}

pub fn cleanup_stale_binaries_in(bin_dir: &Path) {
    for name in [
        "lian.old.exe",
        "liand.old.exe",
        "lian.old",
        "liand.old",
        "lian.exe.old",
        "liand.exe.old",
    ] {
        let candidate = bin_dir.join(name);
        if candidate.is_file() {
            let _ = std::fs::remove_file(&candidate);
        }
    }
}

fn base_url_matches_daemon(base_url: &str, info: &DaemonInfo) -> bool {
    let normalized = base_url.trim().trim_end_matches('/');
    if normalized == info.base_url().trim_end_matches('/') {
        return true;
    }
    let port = info.port;
    matches!(
        normalized,
        s if s == format!("http://127.0.0.1:{port}")
            || s == format!("http://localhost:{port}")
            || s == format!("http://[::1]:{port}")
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PidState {
    Alive,
    Exited,
    Unknown,
}

#[cfg(target_os = "linux")]
fn check_pid_state(pid: u32) -> PidState {
    let stat_path = format!("/proc/{pid}/stat");
    match std::fs::read_to_string(&stat_path) {
        Ok(contents) => {
            // Format: "<pid> (<comm>) <state> ..."; rsplit_once handles spaces/parens in <comm>.
            if let Some(rest) = contents.rsplit_once(')').map(|(_, tail)| tail.trim_start()) {
                if let Some(state) = rest.chars().next() {
                    if matches!(state, 'Z' | 'X' | 'x') {
                        return PidState::Exited;
                    }
                    return PidState::Alive;
                }
            }
            PidState::Alive
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => PidState::Exited,
        Err(_) => PidState::Unknown,
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
fn check_pid_state(pid: u32) -> PidState {
    use std::process::Stdio;
    match Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        Ok(status) if status.success() => PidState::Alive,
        Ok(_) => PidState::Exited,
        Err(_) => PidState::Unknown,
    }
}

#[cfg(windows)]
fn check_pid_state(pid: u32) -> PidState {
    use std::process::Stdio;
    let filter = format!("PID eq {pid}");
    match Command::new("tasklist")
        .args(["/FI", &filter, "/FO", "CSV", "/NH"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        Ok(out) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout);
            let needle = format!(",\"{pid}\",");
            if text.contains(&needle) {
                PidState::Alive
            } else {
                PidState::Exited
            }
        }
        _ => PidState::Unknown,
    }
}

async fn wait_for_daemon_shutdown(
    local_client: &reqwest::Client,
    base_url: &str,
    expected_pid: Option<u32>,
    timeout: Duration,
    poll_interval: Duration,
) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let health_gone = local_client
            .get(format!("{base_url}/v1/health"))
            .timeout(Duration::from_millis(250))
            .send()
            .await
            .map(|r| !r.status().is_success())
            .unwrap_or(true);

        let pid_gone = match expected_pid.map(check_pid_state) {
            Some(PidState::Alive) => false,
            Some(PidState::Exited) | Some(PidState::Unknown) | None => true,
        };

        if health_gone && pid_gone {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(poll_interval).await;
    }
}

fn extract_archive(archive: &Path, dest: &Path) -> Result<()> {
    let is_zip = archive
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.eq_ignore_ascii_case("zip"))
        .unwrap_or(false);

    if is_zip {
        #[cfg(windows)]
        {
            let status = Command::new("powershell")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    &format!(
                        "Expand-Archive -Path '{}' -DestinationPath '{}' -Force",
                        archive.display(),
                        dest.display()
                    ),
                ])
                .status()
                .context("Failed to run PowerShell Expand-Archive")?;
            if !status.success() {
                anyhow::bail!("Expand-Archive failed");
            }
            return Ok(());
        }
        #[cfg(not(windows))]
        {
            let status = Command::new("unzip")
                .args(["-q", "-o"])
                .arg(archive)
                .arg("-d")
                .arg(dest)
                .status()
                .context("Failed to run `unzip`")?;
            if !status.success() {
                anyhow::bail!("unzip failed");
            }
            return Ok(());
        }
    }

    let status = Command::new("tar")
        .args(["-xzf"])
        .arg(archive)
        .arg("-C")
        .arg(dest)
        .status()
        .context("Failed to run `tar` to extract update archive")?;
    if !status.success() {
        anyhow::bail!("tar extraction failed");
    }
    Ok(())
}

fn atomic_replace_binary(src: &Path, dest: &Path) -> Result<()> {
    let staging = dest.with_extension("new");
    std::fs::copy(src, &staging)
        .with_context(|| format!("Failed to stage binary to {}", staging.display()))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o755))?;
        std::fs::rename(&staging, dest)
            .with_context(|| format!("Failed to replace {}", dest.display()))?;
    }

    #[cfg(windows)]
    {
        let backup = dest.with_extension("old.exe");
        let _ = std::fs::remove_file(&backup);
        if dest.exists() {
            std::fs::rename(dest, &backup)
                .with_context(|| format!("Failed to move running binary {} aside", dest.display()))?;
        }
        std::fs::rename(&staging, dest)
            .with_context(|| format!("Failed to place upgraded binary at {}", dest.display()))?;
    }

    Ok(())
}

fn find_file_recursive(dir: &Path, name: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file() && p.file_name().and_then(|s| s.to_str()) == Some(name) {
            return Some(p);
        }
        if p.is_dir() {
            if let Some(found) = find_file_recursive(&p, name) {
                return Some(found);
            }
        }
    }
    None
}

fn find_dir_recursive(dir: &Path, name: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if p.file_name().and_then(|s| s.to_str()) == Some(name) {
                return Some(p);
            }
            if let Some(found) = find_dir_recursive(&p, name) {
                return Some(found);
            }
        }
    }
    None
}

fn replace_app_bundle(src: &Path, dst: &Path, component: &str) -> Result<()> {
    let staging = dst.with_extension(format!("new-{}", std::process::id()));
    let backup = dst.with_extension(format!("old-{}", std::process::id()));
    anyhow::ensure!(!staging.exists() && !backup.exists(), "{component} upgrade staging or backup already exists; inspect {} and {} before retrying", staging.display(), backup.display());
    if let Err(error) = copy_dir_recursive(src, &staging) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(error).with_context(|| format!("Failed to stage the Lian {component} package"));
    }
    if dst.exists() {
        if let Err(error) = std::fs::rename(dst, &backup) {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(error).with_context(|| format!("Quit the Lian {component} app and retry the upgrade"));
        }
    }
    if let Err(error) = std::fs::rename(&staging, dst) {
        let _ = std::fs::remove_dir_all(&staging);
        if backup.exists() {
            if let Err(restore_error) = std::fs::rename(&backup, dst) {
                anyhow::bail!("Lian {component} installation failed ({error}); restoring the previous app also failed ({restore_error}). Recover the previous app from {} to {}", backup.display(), dst.display());
            }
        }
        return Err(error).with_context(|| format!("Failed to install the Lian {component} package"));
    }
    // A still-running Windows GUI can keep its old executable locked.
    let _ = std::fs::remove_dir_all(&backup);
    Ok(())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        if entry.file_type()?.is_symlink() {
            let link = std::fs::read_link(entry.path())?;
            #[cfg(unix)]
            std::os::unix::fs::symlink(link, target)?;
            #[cfg(windows)]
            if entry.path().is_dir() {
                std::os::windows::fs::symlink_dir(link, target)?;
            } else {
                std::os::windows::fs::symlink_file(link, target)?;
            }
        } else if entry.file_type()?.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    std::fs::set_permissions(dst, std::fs::metadata(src)?.permissions())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    #[test]
    fn compare_semver_prerelease_and_build_metadata() {
        // Core & prerelease ordering required by SemVer 2.0 §11.
        let ordered = [
            "0.1.0",
            "0.2.0-alpha",
            "0.2.0-alpha.1",
            "0.2.0-alpha.beta",
            "0.2.0-beta",
            "0.2.0-beta.1",
            "0.2.0-beta.2",
            "0.2.0-beta.11",
            "0.2.0-rc.1",
            "0.2.0-rc.2",
            "0.2.0-rc.10",
            "0.2.0",
            "0.2.1",
            "1.0.0-alpha.1",
            "1.0.0",
        ];
        for pair in ordered.windows(2) {
            assert_eq!(
                compare_semver(pair[0], pair[1]),
                Ordering::Less,
                "expected {} < {}",
                pair[0],
                pair[1]
            );
            assert_eq!(
                compare_semver(pair[1], pair[0]),
                Ordering::Greater,
                "expected {} > {}",
                pair[1],
                pair[0]
            );
        }

        // Build metadata must be ignored for precedence; leading v/V stripped.
        assert_eq!(compare_semver("0.2.0+build.1", "0.2.0+build.2"), Ordering::Equal);
        assert_eq!(compare_semver("0.2.0-rc.1+abc", "v0.2.0-rc.1+def"), Ordering::Equal);
        assert_eq!(compare_semver("v0.2.0-rc.1", "0.2.0"), Ordering::Less);
        assert_eq!(compare_semver("0.2.0-rc-1.2", "0.2.0-rc-1.10"), Ordering::Less);
    }

    #[test]
    fn ed25519_signature_policy_and_verification() {
        // Pinned official release pubkey must decode cleanly as a valid 32-byte Ed25519 key.
        assert!(
            parse_verifying_key(OFFICIAL_RELEASE_PUBKEY).is_ok(),
            "OFFICIAL_RELEASE_PUBKEY must be a valid 32-byte base64 Ed25519 key"
        );

        // Policy defaults to pinned key, honors CLI/env overrides, and only skips on explicit opt-in.
        assert_eq!(
            resolve_signature_policy(None, None, false),
            SignaturePolicy::Verify {
                pubkey_b64: OFFICIAL_RELEASE_PUBKEY.to_string(),
                source: "pinned official release key",
            }
        );
        assert_eq!(
            resolve_signature_policy(None, Some("  env-key  "), false),
            SignaturePolicy::Verify {
                pubkey_b64: "env-key".to_string(),
                source: "LIAN_UPDATE_PUBKEY",
            }
        );
        assert_eq!(
            resolve_signature_policy(Some("cli-key"), Some("env-key"), false),
            SignaturePolicy::Verify {
                pubkey_b64: "cli-key".to_string(),
                source: "--pubkey",
            }
        );
        assert_eq!(
            resolve_signature_policy(None, None, true),
            SignaturePolicy::AllowUnsigned
        );

        // Valid signature accepted; tampered payload, wrong key, and invalid/empty sigs rejected.
        let signing_key = SigningKey::from_bytes(&[7u8; 32]);
        let pubkey_b64 = base64::engine::general_purpose::STANDARD
            .encode(signing_key.verifying_key().to_bytes());
        let manifest = br#"{"version":"0.2.0","targets":{}}"#;
        let sig = signing_key.sign(manifest);
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig.to_bytes());

        assert!(verify_ed25519_signature(&pubkey_b64, manifest, &sig_b64).is_ok());
        assert!(verify_ed25519_signature(&pubkey_b64, br#"{"version":"0.2.1","targets":{}}"#, &sig_b64).is_err());
        assert!(verify_ed25519_signature(OFFICIAL_RELEASE_PUBKEY, manifest, &sig_b64).is_err());
        assert!(verify_ed25519_signature(&pubkey_b64, manifest, "").is_err());
        assert!(verify_ed25519_signature(&pubkey_b64, manifest, "not-valid-base64!!!").is_err());
    }

    #[test]
    fn cleanup_stale_binaries_removes_old_leftovers() {
        let dir = std::env::temp_dir().join(format!("lian-upgrade-cleanup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        for name in ["lian.old.exe", "liand.old.exe", "lian.old", "lian", "liand"] {
            std::fs::write(dir.join(name), b"bin").unwrap();
        }

        cleanup_stale_binaries_in(&dir);

        assert!(!dir.join("lian.old.exe").exists());
        assert!(!dir.join("liand.old.exe").exists());
        assert!(!dir.join("lian.old").exists());
        assert!(dir.join("lian").exists());
        assert!(dir.join("liand").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

