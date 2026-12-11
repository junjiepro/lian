use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result};
use base64::Engine;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use lian_core::current_target_triple;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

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

pub async fn run_upgrade(opts: UpgradeOpts) -> Result<()> {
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

    // Verify Ed25519 detached signature when a public key is provided (or LIAN_UPDATE_PUBKEY is set).
    let pubkey_b64 = opts
        .pubkey
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("LIAN_UPDATE_PUBKEY")
                .ok()
                .filter(|s| !s.trim().is_empty())
        });

    let mut signature_verified = false;
    if let Some(pk) = pubkey_b64 {
        let sig_url = format!("{manifest_url}.sig");
        let sig_text = client
            .get(&sig_url)
            .send()
            .await
            .with_context(|| format!("Failed to fetch manifest signature from {sig_url}"))?
            .error_for_status()
            .with_context(|| format!("Manifest signature not found at {sig_url}"))?
            .text()
            .await?;
        verify_ed25519_signature(&pk, &manifest_bytes, sig_text.trim())?;
        signature_verified = true;
    }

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

    // Gracefully stop running liand before swapping binaries
    let was_running = client
        .get(format!("{}/v1/health", opts.base_url))
        .timeout(Duration::from_millis(1200))
        .send()
        .await
        .map(|r| r.status().is_success())
        .unwrap_or(false);

    if was_running {
        let _ = client
            .post(format!("{}/v1/system/shutdown", opts.base_url))
            .timeout(Duration::from_millis(1500))
            .send()
            .await;
        tokio::time::sleep(Duration::from_millis(450)).await;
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

fn verify_ed25519_signature(pubkey_b64: &str, message: &[u8], sig_b64: &str) -> Result<()> {
    let pk_bytes = base64::engine::general_purpose::STANDARD
        .decode(pubkey_b64.trim())
        .context("Invalid base64 Ed25519 public key")?;
    let pk_arr: [u8; 32] = pk_bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("Ed25519 public key must be 32 bytes"))?;
    let vk = VerifyingKey::from_bytes(&pk_arr)?;

    let sig_bytes = base64::engine::general_purpose::STANDARD
        .decode(sig_b64.trim())
        .context("Invalid base64 Ed25519 signature")?;
    let sig_arr: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("Ed25519 signature must be 64 bytes"))?;
    let sig = Signature::from_bytes(&sig_arr);

    vk.verify(message, &sig)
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

fn compare_semver(a: &str, b: &str) -> std::cmp::Ordering {
    let parse = |s: &str| -> (u64, u64, u64) {
        let core = s.trim_start_matches('v').split('-').next().unwrap_or("");
        let mut parts = core.split('.').map(|p| p.parse::<u64>().unwrap_or(0));
        (
            parts.next().unwrap_or(0),
            parts.next().unwrap_or(0),
            parts.next().unwrap_or(0),
        )
    };
    parse(a).cmp(&parse(b))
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
