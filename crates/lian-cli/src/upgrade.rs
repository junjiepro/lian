use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Result};
use base64::Engine;
use lian_core::{current_target_triple, SystemVersionInfo};
use ring::signature::{UnparsedPublicKey, ED25519};
use serde::{Deserialize, Serialize};
use serde_json::json;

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
    pub reinstall: bool,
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
    anyhow::ensure!(
        !opts.reinstall || !opts.check_only,
        "Reinstallation conflicts with inspection-only checks"
    );
    let current_exe = std::fs::canonicalize(std::env::current_exe()?)?;
    let bin_dir = current_exe
        .parent()
        .context("Failed to locate CLI directory")?;
    let dir = lian_core::data_dir();
    let ownership = if opts.check_only {
        None
    } else {
        anyhow::ensure!(
            opts.base_url.is_empty() || super::is_loopback_url(&opts.base_url),
            "Upgrade mutates only the current local installation, not a remote URL"
        );
        let value = super::uninstall::upgrade_scope(bin_dir, &dir)?;
        super::uninstall::owned_file(
            &value,
            &bin_dir.join(if cfg!(windows) { "lian.exe" } else { "lian" }),
        )?;
        super::uninstall::owned_file(
            &value,
            &bin_dir.join(if cfg!(windows) { "liand.exe" } else { "liand" }),
        )?;
        Some(value)
    };
    let current_version = env!("CARGO_PKG_VERSION").to_string();
    let target = current_target_triple();
    let service_managed = super::service::is_installed()
        && ownership
            .as_ref()
            .is_none_or(|value| value.get("service").is_some());
    let ui_coordination = detect_ui_copy()?;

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
                || format!("Manifest signature verification failed using {source} ({sig_url})"),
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
    let ordering = compare_semver(&latest, &current_version);
    let update_available = ordering.is_gt();
    anyhow::ensure!(
        !opts.reinstall || !ordering.is_lt(),
        "Reinstallation never downgrades the current version"
    );
    let reinstall = opts.reinstall && latest == current_version;
    let artifact = manifest.targets.get(target);

    if opts.check_only || (!update_available && !reinstall) {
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
                    "service_managed": service_managed,
                    "spaces_updated": false,
                    "daemon_restarted": false,
                    "verified_version": null,
                    "ui_coordination": ui_coordination,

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
        format!("No binary archive for target `{target}` in manifest v{latest}")
    })?;

    if !opts.as_json {
        println!("Downloading Lian v{} for {}...", latest, target);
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

    let mut staging = UpgradeStaging::new_in(&lian_core::data_dir())?;
    let tmp_dir = &staging.path;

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
    let archive_root = new_liand
        .parent()
        .context("Missing daemon archive directory")?;
    let new_lian = archive_root.join(lian_name);
    anyhow::ensure!(
        new_lian.is_file(),
        "Downloaded archive missing CLI `{lian_name}` next to `{liand_name}`"
    );

    let dest_lian = bin_dir.join(lian_name);
    let dest_liand = bin_dir.join(liand_name);
    let mut ownership = ownership.context("Missing upgrade ownership snapshot")?;
    let prior_ownership = ownership.clone();
    let old_liand = super::uninstall::owned_file(&ownership, &dest_liand)?;
    let old_lian = super::uninstall::owned_file(&ownership, &dest_lian)?;
    let desktop_updated = archive_root.join("desktop").is_dir();
    let tui_updated = archive_root.join("tui").is_dir();
    let web_updated = archive_root.join("web").is_dir();
    let plugins_updated = archive_root.join("plugins").is_dir();
    let spaces_updated = archive_root.join("spaces").is_dir();
    // Explicit overrides remain independent installations. Never merge into an
    // unowned copy, even when it happens to be inside a generic UI directory.
    for (shipped, path) in [
        (desktop_updated, &ui_coordination.intended_copy),
        (tui_updated, &ui_coordination.intended_tui_copy),
    ] {
        if shipped {
            if let Some(path) = path {
                super::uninstall::owned_file(&ownership,path).context("Intended UI copy is changed/unowned; update that independent copy through its native channel")?;
            }
        }
    }
    let assets = super::uninstall::prepare_assets(archive_root, &ownership)?;
    let mut staged_liand = StagedBinary::new(&new_liand, &dest_liand, old_liand)?;
    let mut staged_lian = StagedBinary::new(&new_lian, &dest_lian, old_lian)?;
    staged_liand.validate_executable()?;
    staged_lian.validate_executable()?;
    super::uninstall::record_backup(&mut ownership, &staged_liand.backup, &staged_liand.expected)?;
    staged_liand.keep_backup = true;
    super::uninstall::record_backup(&mut ownership, &staged_lian.backup, &staged_lian.expected)?;
    staged_lian.keep_backup = true;
    staged_liand.validate_executable()?;
    staged_lian.validate_executable()?;
    let was_running = super::uninstall::stop_for_upgrade(&ownership).await?;
    let updates = [
        (dest_liand.clone(), staged_liand.next.clone()),
        (dest_lian.clone(), staged_lian.next.clone()),
    ];
    let replacement = replace_staged_pair(&mut staged_liand, &mut staged_lian, &mut ownership)
        .and_then(|_| super::uninstall::refresh_replaced(&mut ownership, &updates));
    let restart = was_running;
    if let Err(error) = replacement {
        let recovery = recover_owned_upgrade(
            &mut staged_liand,
            &mut staged_lian,
            &mut ownership,
            &prior_ownership,
            &dest_liand,
            restart,
            &current_version,
        )
        .await;
        return Err(error).context(if recovery.is_ok() {
            "Binary replacement failed; prior binaries and ownership restored"
        } else {
            "Binary replacement/recovery failed; retain captured recovery assets"
        });
    }

    let mut restarted = false;
    let mut verified_version = None;
    let mut restart_error = None;
    let mut retained_backups = Vec::new();
    if restart {
        let startup = async {
            super::service::start_after_owned_upgrade(&mut ownership, &dest_liand).await?;
            verify_daemon_version(&ownership, &latest).await
        }
        .await;
        match startup {
            Ok(version) => {
                restarted = true;
                verified_version = Some(version);
            }
            Err(error) => {
                if error.is::<super::daemon::UncertainStartup>() {
                    restart_error = Some(
                        "Owned startup exit is unverified; retain captured recovery assets"
                            .to_string(),
                    );
                } else {
                    match recover_owned_upgrade(
                        &mut staged_liand,
                        &mut staged_lian,
                        &mut ownership,
                        &prior_ownership,
                        &dest_liand,
                        restart,
                        &current_version,
                    )
                    .await
                    {
                        Ok((backups, version)) => {
                            retained_backups = backups;
                            restarted = restart;
                            verified_version = version;
                            restart_error = Some("Upgrade startup/version failed; prior binaries and ownership restored".to_string());
                        }
                        Err(_) => {
                            restart_error = Some(
                                "Owned startup/recovery failed; retain captured recovery assets"
                                    .to_string(),
                            )
                        }
                    }
                }
            }
        }
    }
    let ok = restart_error.is_none();
    if ok {
        staged_liand.commit();
        staged_lian.commit();
        ownership = assets.with_receipt(ownership, &updates)?.apply()?;
        staging.cleanup()?;
        retained_backups = super::uninstall::cleanup_backups(&mut ownership)?;
    }
    if opts.as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "ok": ok,
                "upgraded_from": current_version,
                "upgraded_to": latest,
                "signature_verified": signature_verified,
                "sha256": actual_sha,
                "service_managed": service_managed,
                "spaces_updated": spaces_updated && ok,
                "spaces_dir": bin_dir.join("spaces"),
                "daemon_restarted": restarted,
                "verified_version": verified_version,
                "desktop_updated": desktop_updated && ok,
                "tui_updated": tui_updated && ok,
                "web_updated": web_updated && ok,
                "plugins_updated": plugins_updated && ok,
                "retained_backups": retained_backups,
                "ui_coordination": ui_coordination,
                "error": restart_error,
            }))?
        );
    } else {
        if ok {
            println!("Upgraded Lian v{current_version} -> v{latest} (SHA-256 verified, Ed25519 verified={signature_verified})");
        } else {
            eprintln!("Owned upgrade failed; captured recovery state is preserved");
        }
        if !retained_backups.is_empty() {
            println!(
                "Retained {} changed/locked recovery backups; recorded ownership is preserved.",
                retained_backups.len()
            );
        }
        if let Some(version) = verified_version {
            if ok {
                println!(
                    "liand restarted and verified at v{version} (service_managed={service_managed})"
                );
            } else {
                println!("Prior owned daemon restored and verified at v{version}");
            }
        }
        if let Some(path) = &ui_coordination.separate_copy {
            println!("Separate desktop: {} (updated={}); reopen this copy, or use `lian ui` for the combined bundle.", path.display(), ui_coordination.separate_copy_updated);
        }
        if let Some(path) = &ui_coordination.separate_tui_copy {
            println!("Separate TUI: {} (updated={}); reopen this copy, or use `lian ui --tui` for the combined bundle.", path.display(), ui_coordination.separate_tui_copy_updated);
        }
    }
    if let Some(error) = restart_error {
        anyhow::bail!("Owned upgrade failed: {error}");
    }

    Ok(())
}

async fn recover_owned_upgrade(
    daemon: &mut StagedBinary,
    cli: &mut StagedBinary,
    ownership: &mut serde_json::Value,
    previous: &serde_json::Value,
    binary: &Path,
    restart: bool,
    version: &str,
) -> Result<(Vec<PathBuf>, Option<String>)> {
    super::uninstall::stop_for_upgrade(ownership).await?;
    // Do not restore over an unknown live process, even if metadata is local.
    super::uninstall::restart_scope(ownership)?;
    restore_staged_pair(daemon, cli, ownership)?;
    let retained = super::uninstall::restore_upgrade_snapshot(ownership, previous)?;
    let verified = if restart {
        super::service::start_after_owned_upgrade(ownership, binary).await?;
        Some(verify_daemon_version(ownership, version).await?)
    } else {
        None
    };
    Ok((retained, verified))
}

/// Owns only a freshly created, unpredictable directory. Never adopts or
/// removes a path left by another process, even on a name collision.
struct UpgradeStaging {
    path: PathBuf,
    cleaned: bool,
}

fn create_private_dir(path: &Path, recursive: bool) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(recursive);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

impl UpgradeStaging {
    fn new_in(base: &Path) -> Result<Self> {
        create_private_dir(base, true)?;
        // Resolve once so an alias cannot redirect later verification/copies.
        let base = std::fs::canonicalize(base)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let metadata = std::fs::metadata(&base)?;
            anyhow::ensure!(
                metadata.uid() == unsafe { libc::geteuid() } && metadata.mode() & 0o022 == 0,
                "Upgrade data directory must be user-owned and not group/world writable: {}",
                base.display()
            );
        }
        for _ in 0..16 {
            use ring::rand::SecureRandom;
            let mut random = [0u8; 32];
            ring::rand::SystemRandom::new()
                .fill(&mut random)
                .map_err(|_| anyhow::anyhow!("CSPRNG failed creating upgrade staging directory"))?;
            let suffix = digest_hex(&random);
            let path = base.join(format!("upgrade-{suffix}"));
            match create_private_dir(&path, false) {
                Ok(()) => {
                    return Ok(Self {
                        path,
                        cleaned: false,
                    })
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(error).context("Failed to create private upgrade staging directory")
                }
            }
        }
        anyhow::bail!("Could not allocate a fresh private upgrade staging directory")
    }

    fn cleanup(&mut self) -> Result<()> {
        if !self.cleaned {
            std::fs::remove_dir_all(&self.path).with_context(|| {
                format!("Failed to clean upgrade staging {}", self.path.display())
            })?;
            self.cleaned = true;
        }
        Ok(())
    }
}

impl Drop for UpgradeStaging {
    fn drop(&mut self) {
        if let Err(error) = self.cleanup() {
            eprintln!("WARNING: {error:#}");
        }
    }
}

#[derive(Debug, Serialize)]
struct UiCoordination {
    intended_copy: Option<PathBuf>,
    separate_copy: Option<PathBuf>,
    separate_copy_updated: bool,
    intended_tui_copy: Option<PathBuf>,
    separate_tui_copy: Option<PathBuf>,
    separate_tui_copy_updated: bool,
    restart_required: bool,
    note: &'static str,
}

fn detect_ui_copy() -> Result<UiCoordination> {
    let data_desktop = std::path::absolute(lian_core::data_dir().join("desktop"))?;
    let mut intended = super::ui::desktop_path().ok();
    if std::env::var_os("LIAN_UI_BIN").is_some_and(|value| !value.is_empty()) {
        intended = Some(super::ui::desktop_path()?);
    }
    if intended.is_none() {
        if let Some(home) = dirs::home_dir() {
            #[cfg(target_os = "linux")]
            let candidates = [
                home.join(".local/share/lian/Lian/Lian"),
                home.join(".local/share/lian/Lian"),
            ];
            #[cfg(target_os = "macos")]
            let candidates = [
                home.join("Applications/Lian.app"),
                PathBuf::from("/Applications/Lian.app"),
            ];
            #[cfg(target_os = "windows")]
            let candidates = {
                let local = std::env::var_os("LOCALAPPDATA")
                    .map(PathBuf::from)
                    .unwrap_or(home);
                [
                    local.join("Lian/Lian.exe"),
                    local.join("Programs/Lian/Lian.exe"),
                ]
            };
            intended = candidates
                .into_iter()
                .find(|path| path.is_file() || path.join("Contents/MacOS/Lian").is_file());
        }
    }
    let separate = intended
        .as_ref()
        .map(std::path::absolute)
        .transpose()?
        .filter(|path| !path.starts_with(&data_desktop));
    // A CLI-sibling desktop tree is a second installation too: the managed
    // data-dir desktop update alone would otherwise leave that copy outdated.
    let mut intended_tui = super::ui::tui_path().ok();
    if std::env::var_os("LIAN_TUI_BIN").is_some_and(|value| !value.is_empty()) {
        intended_tui = Some(super::ui::tui_path()?);
    }
    let data_tui = std::path::absolute(lian_core::data_dir().join("tui"))?;
    let separate_tui = intended_tui
        .as_ref()
        .map(std::path::absolute)
        .transpose()?
        .filter(|path| !path.starts_with(&data_tui));
    Ok(UiCoordination {
        restart_required: intended.is_some() || intended_tui.is_some(),
        intended_copy: intended,
        separate_copy: separate,
        separate_copy_updated: false,
        intended_tui_copy: intended_tui,
        separate_tui_copy: separate_tui,
        separate_tui_copy_updated: false,
        note: "Exit desktop/TUI before upgrade; reopen the intended copy afterward. Only verified installation-owned bundled files are updated. Independent LIAN_UI_BIN/LIAN_TUI_BIN copies retain their own update channel and are never silently merged or redirected.",
    })
}

async fn verify_daemon_version(ownership: &serde_json::Value, expected: &str) -> Result<String> {
    let info = super::uninstall::verified_daemon(ownership)?;
    anyhow::ensure!(
        super::is_loopback_url(&info.base_url()),
        "Owned daemon endpoint is not local"
    );
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_millis(1500))
        .build()?;
    // A dynamic port can change during restart. Use only freshly read local
    // metadata and its token, not the CLI's pre-upgrade discovery cache.
    let version: SystemVersionInfo = client
        .get(format!("{}/v1/system/version", info.base_url()))
        .bearer_auth(&info.token)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    anyhow::ensure!(
        version.version.trim_start_matches('v') == expected.trim_start_matches('v'),
        "Restarted daemon version mismatch: expected v{expected}, received v{} (pid={})",
        version.version,
        info.pid
    );
    anyhow::ensure!(
        super::service::status(&info.base_url()).await?.health_ok,
        "Restarted daemon failed its health check"
    );
    Ok(version.version)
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

fn parse_verifying_key(pubkey_b64: &str) -> Result<[u8; 32]> {
    let trimmed = pubkey_b64.trim();
    anyhow::ensure!(!trimmed.is_empty(), "Ed25519 public key is empty");
    let pk_bytes = base64::engine::general_purpose::STANDARD
        .decode(trimmed)
        .context("Invalid base64 Ed25519 public key")?;
    let pk_arr: [u8; 32] = pk_bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("Ed25519 public key must be 32 bytes"))?;
    Ok(pk_arr)
}

fn verify_ed25519_signature(pubkey_b64: &str, message: &[u8], sig_b64: &str) -> Result<()> {
    let pk_arr = parse_verifying_key(pubkey_b64)?;

    let sig_trimmed = sig_b64.trim();
    anyhow::ensure!(!sig_trimmed.is_empty(), "Ed25519 signature is empty");
    let sig_bytes = base64::engine::general_purpose::STANDARD
        .decode(sig_trimmed)
        .context("Invalid base64 Ed25519 signature")?;
    let sig_arr: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("Ed25519 signature must be 64 bytes"))?;

    UnparsedPublicKey::new(&ED25519, &pk_arr)
        .verify(message, &sig_arr)
        .map_err(|_| {
            anyhow::anyhow!("Ed25519 signature verification failed for update manifest")
        })?;
    Ok(())
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    digest_hex(digest.as_ref())
}

pub(crate) fn digest_hex(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn parse_semver(raw: &str) -> ((u64, u64, u64), Option<&str>) {
    let s = raw.trim();
    let s = s
        .strip_prefix('v')
        .or_else(|| s.strip_prefix('V'))
        .unwrap_or(s);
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

pub(crate) fn pid_alive(pid: u32) -> bool {
    check_pid_state(pid) == PidState::Alive
}

pub(crate) async fn wait_for_daemon_shutdown(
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
            Some(PidState::Exited) | None => true,
            Some(PidState::Unknown) => false,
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

fn image_bytes(file: &mut std::fs::File, offset: u64, length: usize, size: u64) -> Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    anyhow::ensure!(
        length <= 65536
            && offset
                .checked_add(length as u64)
                .is_some_and(|end| end <= size),
        "Truncated or oversized native image structure"
    );
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = vec![0; length];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

#[cfg(target_os = "linux")]
fn native_image(file: &mut std::fs::File, size: u64) -> Result<()> {
    let header = image_bytes(file, 0, 64, size)?;
    let machine = if cfg!(target_arch = "x86_64") {
        62
    } else if cfg!(target_arch = "aarch64") {
        183
    } else {
        0
    };
    anyhow::ensure!(
        &header[..7] == b"\x7fELF\x02\x01\x01"
            && machine != 0
            && matches!(u16::from_le_bytes(header[16..18].try_into()?), 2 | 3)
            && u16::from_le_bytes(header[18..20].try_into()?) == machine
            && u32::from_le_bytes(header[20..24].try_into()?) == 1
            && u16::from_le_bytes(header[52..54].try_into()?) == 64
            && u16::from_le_bytes(header[54..56].try_into()?) == 56,
        "Not a supported native ELF executable"
    );
    let count = u16::from_le_bytes(header[56..58].try_into()?) as usize;
    anyhow::ensure!(
        (1..=256).contains(&count),
        "Invalid ELF program-header count"
    );
    let offset = u64::from_le_bytes(header[32..40].try_into()?);
    let entry = u64::from_le_bytes(header[24..32].try_into()?);
    let table = image_bytes(file, offset, count * 56, size)?;
    let mut executable = false;
    for segment in table.chunks_exact(56) {
        if u32::from_le_bytes(segment[..4].try_into()?) != 1 {
            continue;
        }
        let flags = u32::from_le_bytes(segment[4..8].try_into()?);
        let offset = u64::from_le_bytes(segment[8..16].try_into()?);
        let address = u64::from_le_bytes(segment[16..24].try_into()?);
        let length = u64::from_le_bytes(segment[32..40].try_into()?);
        let memory = u64::from_le_bytes(segment[40..48].try_into()?);
        anyhow::ensure!(
            length <= memory
                && offset.checked_add(length).is_some_and(|end| end <= size)
                && address.checked_add(memory).is_some(),
            "Invalid ELF load segment"
        );
        executable |= flags & 1 != 0
            && entry >= address
            && address.checked_add(length).is_some_and(|end| entry < end);
    }
    anyhow::ensure!(
        executable,
        "ELF entry is not inside a file-backed executable segment"
    );
    Ok(())
}

#[cfg(windows)]
fn native_image(file: &mut std::fs::File, size: u64) -> Result<()> {
    let dos = image_bytes(file, 0, 64, size)?;
    anyhow::ensure!(&dos[..2] == b"MZ", "Missing PE DOS header");
    let offset = u32::from_le_bytes(dos[60..64].try_into()?) as u64;
    let header = image_bytes(file, offset, 24, size)?;
    let machine = if cfg!(target_arch = "x86_64") {
        0x8664
    } else if cfg!(target_arch = "aarch64") {
        0xaa64
    } else {
        0
    };
    let flags = u16::from_le_bytes(header[22..24].try_into()?);
    anyhow::ensure!(
        &header[..4] == b"PE\0\0"
            && machine != 0
            && u16::from_le_bytes(header[4..6].try_into()?) == machine
            && flags & 2 != 0
            && flags & 0x2000 == 0,
        "Not a native PE executable"
    );
    let count = u16::from_le_bytes(header[6..8].try_into()?) as usize;
    let length = u16::from_le_bytes(header[20..22].try_into()?) as usize;
    anyhow::ensure!(
        (1..=96).contains(&count) && (112..=4096).contains(&length),
        "Invalid PE header lengths"
    );
    let optional = image_bytes(file, offset + 24, length, size)?;
    anyhow::ensure!(
        u16::from_le_bytes(optional[..2].try_into()?) == 0x20b,
        "PE executable is not 64-bit"
    );
    let entry = u32::from_le_bytes(optional[16..20].try_into()?) as u64;
    let image_size = u32::from_le_bytes(optional[56..60].try_into()?) as u64;
    let headers = u32::from_le_bytes(optional[60..64].try_into()?) as u64;
    let table = image_bytes(file, offset + 24 + length as u64, count * 40, size)?;
    anyhow::ensure!(
        headers <= size && headers >= offset + 24 + length as u64 + table.len() as u64,
        "Invalid PE header extent"
    );
    let mut executable = false;
    for section in table.chunks_exact(40) {
        let memory = u32::from_le_bytes(section[8..12].try_into()?) as u64;
        let address = u32::from_le_bytes(section[12..16].try_into()?) as u64;
        let length = u32::from_le_bytes(section[16..20].try_into()?) as u64;
        let offset = u32::from_le_bytes(section[20..24].try_into()?) as u64;
        let flags = u32::from_le_bytes(section[36..40].try_into()?);
        anyhow::ensure!(
            offset.checked_add(length).is_some_and(|end| end <= size)
                && address
                    .checked_add(memory.max(length))
                    .is_some_and(|end| end <= image_size),
            "Invalid PE section extent"
        );
        executable |= flags & 0x20000000 != 0 && entry >= address && entry < address + length;
    }
    anyhow::ensure!(
        executable,
        "PE entry is not inside a file-backed executable section"
    );
    Ok(())
}

#[cfg(target_os = "macos")]
fn native_image(file: &mut std::fs::File, size: u64) -> Result<()> {
    let expected = if cfg!(target_arch = "x86_64") {
        0x01000007
    } else if cfg!(target_arch = "aarch64") {
        0x0100000c
    } else {
        0
    };
    let prefix = image_bytes(file, 0, 32, size)?;
    let magic = u32::from_be_bytes(prefix[..4].try_into()?);
    let (mut base, mut extent) = (0, size);
    if matches!(magic, 0xcafebabe | 0xbebafeca | 0xcafebabf | 0xbfbafeca) {
        let little = matches!(magic, 0xbebafeca | 0xbfbafeca);
        let read32 = if little {
            u32::from_le_bytes
        } else {
            u32::from_be_bytes
        };
        let read64 = if little {
            u64::from_le_bytes
        } else {
            u64::from_be_bytes
        };
        let count = read32(prefix[4..8].try_into()?) as usize;
        let stride = if matches!(magic, 0xcafebabf | 0xbfbafeca) {
            32
        } else {
            20
        };
        anyhow::ensure!(
            (1..=16).contains(&count),
            "Invalid Mach-O universal architecture count"
        );
        let table = image_bytes(file, 8, count * stride, size)?;
        let mut found = false;
        for architecture in table.chunks_exact(stride) {
            if read32(architecture[..4].try_into()?) != expected {
                continue;
            }
            anyhow::ensure!(!found, "Ambiguous native Mach-O architecture");
            found = true;
            if stride == 32 {
                base = read64(architecture[8..16].try_into()?);
                extent = read64(architecture[16..24].try_into()?);
            } else {
                base = read32(architecture[8..12].try_into()?) as u64;
                extent = read32(architecture[12..16].try_into()?) as u64;
            }
        }
        anyhow::ensure!(
            found && base.checked_add(extent).is_some_and(|end| end <= size),
            "Missing/truncated native Mach-O architecture"
        );
    }
    let header = image_bytes(file, base, 32, base + extent)?;
    anyhow::ensure!(
        &header[..4] == b"\xcf\xfa\xed\xfe"
            && expected != 0
            && u32::from_le_bytes(header[4..8].try_into()?) == expected
            && u32::from_le_bytes(header[12..16].try_into()?) == 2,
        "Not a native Mach-O executable"
    );
    let count = u32::from_le_bytes(header[16..20].try_into()?) as usize;
    let length = u32::from_le_bytes(header[20..24].try_into()?) as usize;
    anyhow::ensure!(
        (1..=256).contains(&count),
        "Invalid Mach-O load-command count"
    );
    let commands = image_bytes(file, base + 32, length, base + extent)?;
    let mut offset = 0;
    let mut entry = None;
    let mut segments = Vec::new();
    for _ in 0..count {
        let header = commands
            .get(offset..offset + 8)
            .context("Truncated Mach-O load command")?;
        let kind = u32::from_le_bytes(header[..4].try_into()?);
        let length = u32::from_le_bytes(header[4..8].try_into()?) as usize;
        anyhow::ensure!(
            length >= 8 && length % 8 == 0,
            "Invalid Mach-O load-command length"
        );
        let command = commands
            .get(offset..offset + length)
            .context("Truncated Mach-O load command")?;
        if kind == 0x19 {
            anyhow::ensure!(length >= 72, "Truncated Mach-O segment");
            let start = u64::from_le_bytes(command[40..48].try_into()?);
            let size = u64::from_le_bytes(command[48..56].try_into()?);
            let flags = u32::from_le_bytes(command[60..64].try_into()?);
            anyhow::ensure!(
                start.checked_add(size).is_some_and(|end| end <= extent),
                "Invalid Mach-O segment extent"
            );
            if flags & 4 != 0 {
                segments.push((start, size));
            }
        } else if kind == 0x80000028 {
            anyhow::ensure!(
                length >= 24 && entry.is_none(),
                "Invalid Mach-O entry command"
            );
            entry = Some(u64::from_le_bytes(command[8..16].try_into()?));
        }
        offset += length;
    }
    anyhow::ensure!(
        offset == commands.len()
            && entry.is_some_and(|entry| segments
                .iter()
                .any(|(start, length)| entry >= *start && entry < start + length)),
        "Mach-O entry is not inside a file-backed executable segment"
    );
    Ok(())
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
fn native_image(_file: &mut std::fs::File, _size: u64) -> Result<()> {
    anyhow::bail!("Native image verification is unavailable on this platform")
}

#[cfg(windows)]
fn executable_permission(path: &Path) -> Result<()> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(
            path: *const u16,
            access: u32,
            share: u32,
            security: *const c_void,
            creation: u32,
            flags: u32,
            template: *mut c_void,
        ) -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            0x20000000,
            7,
            std::ptr::null(),
            3,
            0x80,
            std::ptr::null_mut(),
        )
    };
    anyhow::ensure!(
        !handle.is_null() && handle as usize != usize::MAX,
        "Windows execute permission is unavailable"
    );
    unsafe {
        CloseHandle(handle);
    }
    Ok(())
}

struct StagedBinary {
    destination: PathBuf,
    staging: PathBuf,
    backup: PathBuf,
    replaced: bool,
    keep_backup: bool,
    expected: serde_json::Value,
    next: serde_json::Value,
    backup_owned: bool,
}

fn copy_new(source: &Path, destination: &Path) -> Result<()> {
    let metadata = std::fs::metadata(source)?;
    anyhow::ensure!(
        metadata.is_file() && metadata.len() <= 256 * 1024 * 1024,
        "Invalid staging source"
    );
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)?;
    let copied = std::io::copy(
        &mut std::io::Read::take(std::fs::File::open(source)?, metadata.len() + 1),
        &mut file,
    )?;
    anyhow::ensure!(
        copied == metadata.len(),
        "Binary source changed during copying"
    );
    file.sync_all()?;
    std::fs::set_permissions(destination, metadata.permissions())?;
    Ok(())
}

impl StagedBinary {
    fn new(source: &Path, destination: &Path, expected: serde_json::Value) -> Result<Self> {
        anyhow::ensure!(
            super::uninstall::matches(destination, &expected),
            "Binary changed before staging"
        );
        let next = super::uninstall::source_entry(&expected, source)?;
        let staging = destination.with_extension(if cfg!(windows) {
            format!("new-{}.exe", std::process::id())
        } else {
            format!("new-{}", std::process::id())
        });
        let backup = destination.with_extension("bak");
        // Check before taking ownership: Drop must never delete existing recovery files.
        anyhow::ensure!(
            !staging.exists() && !backup.exists(),
            "Upgrade staging/backup already exists; inspect {} and {} before retrying",
            staging.display(),
            backup.display()
        );
        anyhow::ensure!(
            source.is_file() && std::fs::metadata(source)?.len() > 0,
            "Empty or missing update binary {}",
            source.display()
        );
        copy_new(source, &staging).with_context(|| {
            format!(
                "Failed to stage binary to {}; inspect it before retrying",
                staging.display()
            )
        })?;
        let mut staged = Self {
            destination: destination.to_owned(),
            staging,
            backup,
            replaced: false,
            keep_backup: false,
            expected,
            next,
            backup_owned: false,
        };
        anyhow::ensure!(
            super::uninstall::matches(&staged.staging, &staged.next),
            "Staged binary differs from its captured source"
        );
        anyhow::ensure!(
            super::uninstall::matches(destination, &staged.expected),
            "Binary changed before backup"
        );
        copy_new(destination, &staged.backup).with_context(|| {
            format!(
                "Failed to back up {}; inspect {} before retrying",
                destination.display(),
                staged.backup.display()
            )
        })?;
        staged.backup_owned = true;
        anyhow::ensure!(
            super::uninstall::matches(&staged.backup, &staged.expected),
            "Backup differs from its captured owned source"
        );
        Ok(staged)
    }

    fn validate_executable(&self) -> Result<()> {
        // liand has no --version switch: executing it here would start a second
        // daemon. Validate captured bytes and the native executable header only.
        anyhow::ensure!(
            super::uninstall::matches(&self.staging, &self.next),
            "Staged binary integrity check failed"
        );
        let metadata = std::fs::metadata(&self.staging)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            anyhow::ensure!(
                metadata.permissions().mode() & 0o100 != 0,
                "Staged binary lacks owner execute permission"
            );
        }
        #[cfg(windows)]
        executable_permission(&self.staging)?;
        native_image(&mut std::fs::File::open(&self.staging)?, metadata.len())
    }

    fn replace(&mut self, value: &mut serde_json::Value) -> Result<()> {
        super::uninstall::upgrade_current(value)?;
        self.validate_executable()?;
        anyhow::ensure!(
            super::uninstall::matches(&self.destination, &self.expected)
                && super::uninstall::matches(&self.staging, &self.next)
                && self.backup_owned
                && super::uninstall::matches(&self.backup, &self.expected),
            "Binary/staging/backup changed before replacement"
        );
        #[cfg(windows)]
        {
            // Never remove an existing .old.exe. It may belong to another user
            // operation or still contain this process's locked original image.
            let old = self.destination.with_extension("old.exe");
            anyhow::ensure!(
                std::fs::symlink_metadata(&old)
                    .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound),
                "Existing old executable requires inspection: {}",
                old.display()
            );
            std::fs::rename(&self.destination, &old)
                .with_context(|| format!("Failed to move {} aside", self.destination.display()))?;
            self.replaced = true;
            super::uninstall::record_backup(value, &old, &self.expected)?;
        }
        std::fs::rename(&self.staging, &self.destination)
            .with_context(|| format!("Failed to replace {}", self.destination.display()))?;
        self.replaced = true;
        Ok(())
    }

    fn restore(&mut self) -> Result<()> {
        if !self.replaced {
            return Ok(());
        }
        anyhow::ensure!(
            self.backup_owned && super::uninstall::matches(&self.backup, &self.expected),
            "Changed recovery backup must be retained for manual inspection"
        );
        match std::fs::symlink_metadata(&self.destination) {
            Ok(_) => {
                anyhow::ensure!(
                    super::uninstall::matches(&self.destination, &self.next),
                    "Changed replacement must be retained for manual inspection"
                );
                #[cfg(windows)]
                std::fs::remove_file(&self.destination)?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        std::fs::rename(&self.backup, &self.destination).with_context(|| {
            format!(
                "Restore {} manually from {}",
                self.destination.display(),
                self.backup.display()
            )
        })?;
        self.backup_owned = false;
        self.replaced = false;
        Ok(())
    }

    fn commit(&mut self) {
        self.replaced = false;
        // Only receipt-verified explicit cleanup may now remove this backup.
        self.keep_backup = true;
    }
}

impl Drop for StagedBinary {
    fn drop(&mut self) {
        if super::uninstall::matches(&self.staging, &self.next) {
            let _ = std::fs::remove_file(&self.staging);
        }
        if self.backup_owned
            && !self.keep_backup
            && super::uninstall::matches(&self.backup, &self.expected)
        {
            let _ = std::fs::remove_file(&self.backup);
        }
    }
}

fn restore_staged_pair(
    first: &mut StagedBinary,
    second: &mut StagedBinary,
    value: &serde_json::Value,
) -> Result<()> {
    super::uninstall::upgrade_current(value)?;
    let second_restore = second.restore();
    let first_restore = first.restore();
    anyhow::ensure!(second_restore.is_ok() && first_restore.is_ok(), "Rollback failed: liand={first_restore:?}, lian={second_restore:?}; retain recorded backups for recovery");
    Ok(())
}

fn replace_staged_pair(
    first: &mut StagedBinary,
    second: &mut StagedBinary,
    value: &mut serde_json::Value,
) -> Result<()> {
    if let Err(error) = first.replace(value).and_then(|_| second.replace(value)) {
        restore_staged_pair(first, second, value)?;
        return Err(error).context("Binary replacement failed; previous binaries restored");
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

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    #[test]
    fn upgrade_staging_is_private_fresh_and_refuses_existing_paths() {
        let root = std::env::temp_dir().join(format!(
            "lian-staging-test-{}-{}",
            std::process::id(),
            now_test_suffix()
        ));
        create_private_dir(&root, false).unwrap();
        let mut first = UpgradeStaging::new_in(&root).unwrap();
        let mut second = UpgradeStaging::new_in(&root).unwrap();
        assert_ne!(first.path, second.path);
        std::fs::write(first.path.join("sentinel"), b"untouched").unwrap();
        assert_eq!(
            create_private_dir(&first.path, false).unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            std::fs::read(first.path.join("sentinel")).unwrap(),
            b"untouched"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&first.path).unwrap().permissions().mode() & 0o777,
                0o700
            );
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o777)).unwrap();
            assert!(UpgradeStaging::new_in(&root).is_err());
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        first.cleanup().unwrap();
        second.cleanup().unwrap();
        std::fs::remove_dir(&root).unwrap();
    }

    fn now_test_suffix() -> String {
        use ring::rand::SecureRandom;
        let mut bytes = [0u8; 16];
        ring::rand::SystemRandom::new().fill(&mut bytes).unwrap();
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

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
        assert_eq!(
            compare_semver("0.2.0+build.1", "0.2.0+build.2"),
            Ordering::Equal
        );
        assert_eq!(
            compare_semver("0.2.0-rc.1+abc", "v0.2.0-rc.1+def"),
            Ordering::Equal
        );
        assert_eq!(compare_semver("v0.2.0-rc.1", "0.2.0"), Ordering::Less);
        assert_eq!(
            compare_semver("0.2.0-rc-1.2", "0.2.0-rc-1.10"),
            Ordering::Less
        );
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
        let signing_key = Ed25519KeyPair::from_seed_unchecked(&[7u8; 32]).unwrap();
        let pubkey_b64 =
            base64::engine::general_purpose::STANDARD.encode(signing_key.public_key().as_ref());
        let manifest = br#"{"version":"0.2.0","targets":{}}"#;
        let sig = signing_key.sign(manifest);
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig.as_ref());

        assert!(verify_ed25519_signature(&pubkey_b64, manifest, &sig_b64).is_ok());
        assert!(verify_ed25519_signature(
            &pubkey_b64,
            br#"{"version":"0.2.1","targets":{}}"#,
            &sig_b64
        )
        .is_err());
        assert!(verify_ed25519_signature(OFFICIAL_RELEASE_PUBKEY, manifest, &sig_b64).is_err());
        assert!(verify_ed25519_signature(&pubkey_b64, manifest, "").is_err());
        assert!(verify_ed25519_signature(&pubkey_b64, manifest, "not-valid-base64!!!").is_err());
    }
}
