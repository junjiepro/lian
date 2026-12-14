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
    let service_managed = super::service::is_installed();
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

    let current_exe = std::env::current_exe()?;
    let bin_dir = current_exe
        .parent()
        .context("Failed to locate current executable directory")?;
    let dest_lian = bin_dir.join(lian_name);
    let dest_liand = bin_dir.join(liand_name);
    let dir = lian_core::data_dir();

    // Quit UI/TUI before upgrading. A locked native copy fails before the daemon
    // is stopped; do not silently update a different copy and reopen the old one.
    let new_desktop = archive_root.join("desktop");
    let desktop_updated = new_desktop.is_dir();
    let mut ui_coordination = ui_coordination;
    if desktop_updated {
        if let Some(path) = &ui_coordination.separate_copy {
            update_separate_ui(&new_desktop, path, bin_dir)?;
            ui_coordination.separate_copy_updated = true;
        }
        replace_app_bundle(&new_desktop, &dir.join("desktop"), "native desktop")?;
    }
    let new_tui = archive_root.join("tui");
    let tui_updated = new_tui.is_dir();
    if tui_updated {
        if let Some(path) = &ui_coordination.separate_tui_copy {
            let source = new_tui.join("Lian").join(if cfg!(windows) {
                "lian-tui.exe"
            } else {
                "lian-tui"
            });
            let source = if source.is_file() {
                source
            } else {
                new_tui
                    .join("Lian")
                    .join(if cfg!(windows) { "lian.exe" } else { "lian" })
            };
            update_separate_runner(&source, path, bin_dir, "TUI")?;
            ui_coordination.separate_tui_copy_updated = true;
        }
        replace_app_bundle(&new_tui, &dir.join("tui"), "TUI")?;
    }
    let new_web = archive_root.join("web");
    let web_updated = new_web.is_dir();
    if web_updated {
        replace_app_bundle(&new_web, &dir.join("web"), "Local Web")?;
    }
    let new_plugins = archive_root.join("plugins");
    let plugins_updated = new_plugins.is_dir();
    if plugins_updated {
        merge_bundled_dir(&new_plugins, &dir.join("plugins"))?;
    }
    // Built-ins live beside liand (the daemon's existing discovery contract),
    // never in the user's mutable <data_dir>/spaces tree.
    let new_spaces = archive_root.join("spaces");
    let spaces_updated = new_spaces.is_dir();
    if spaces_updated {
        let user_spaces = dir.join("spaces");
        ensure_builtin_destination(&bin_dir.join("spaces"), &user_spaces)?;
        merge_bundled_dir(&new_spaces, &bin_dir.join("spaces"))?;
        if let Some(custom) = std::env::var_os("LIAN_BUILTIN_SPACES_DIR").filter(|s| !s.is_empty())
        {
            let custom = std::path::absolute(PathBuf::from(custom))?;
            ensure_builtin_destination(&custom, &user_spaces)?;
            if custom != bin_dir.join("spaces") {
                merge_bundled_dir(&new_spaces, &custom)?;
            }
        }
    }

    if !opts.as_json && (desktop_updated || tui_updated) {
        println!("Native bundles updated. Reopen the intended desktop/TUI copy after the upgrade; running UI processes are not forcibly terminated.");
    }
    // Stage on the destination filesystem and validate BOTH executables while
    // liand is still running. Copy/permission/executable failures must not stop it.
    let mut staged_liand = StagedBinary::new(&new_liand, &dest_liand)?;
    let mut staged_lian = StagedBinary::new(&new_lian, &dest_lian)?;
    staged_liand.validate_executable(&new_liand)?;
    staged_lian.validate_executable(&new_lian)?;
    // Every verification and copy used this same private tree. Fail cleanup
    // before stopping the daemon, rather than silently reusing a stale path.
    staging.cleanup()?;
    // Stop the manager, not just HTTP, so it cannot respawn liand during the swap.
    let was_running = super::service::stop_for_upgrade(&opts.base_url).await?;
    let replacement = replace_staged_pair(&mut staged_liand, &mut staged_lian);
    if let Err(error) = replacement {
        if service_managed || was_running {
            if let Err(restart_error) = super::service::start_after_upgrade(&dest_liand).await {
                return Err(error).context(format!("Binary replacement failed; recovering daemon startup also failed: {restart_error:#}"));
            }
        }
        return Err(error);
    }

    let mut restarted = false;
    let mut verified_version = None;
    let mut restart_error = None;
    if service_managed || was_running {
        let result = if service_managed {
            super::service::start_after_upgrade(&dest_liand).await
        } else {
            super::daemon::spawn_and_wait(&dest_liand).await.map(|_| ())
        };
        match result {
            Ok(()) => {
                restarted = true;
                match verify_daemon_version(&latest).await {
                    Ok(version) => verified_version = Some(version),
                    Err(error) => restart_error = Some(format!("{error:#}")),
                }
            }
            Err(error) => restart_error = Some(format!("{error:#}")),
        }
    }
    let ok = restart_error.is_none();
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
                "spaces_updated": spaces_updated,
                "spaces_dir": bin_dir.join("spaces"),
                "daemon_restarted": restarted,
                "verified_version": verified_version,
                "desktop_updated": desktop_updated,
                "tui_updated": tui_updated,
                "web_updated": web_updated,
                "plugins_updated": plugins_updated,
                "ui_coordination": ui_coordination,
                "error": restart_error,
            }))?
        );
    } else {
        println!("Upgraded Lian v{current_version} -> v{latest} (SHA-256 verified, Ed25519 verified={signature_verified})");
        if let Some(version) = verified_version {
            println!(
                "liand restarted and verified at v{version} (service_managed={service_managed})"
            );
        }
        if let Some(path) = &ui_coordination.separate_copy {
            println!("Separate desktop: {} (updated={}); reopen this copy, or use `lian ui` for the combined bundle.", path.display(), ui_coordination.separate_copy_updated);
        }
        if let Some(path) = &ui_coordination.separate_tui_copy {
            println!("Separate TUI: {} (updated={}); reopen this copy, or use `lian ui --tui` for the combined bundle.", path.display(), ui_coordination.separate_tui_copy_updated);
        }
    }
    if let Some(error) = restart_error {
        anyhow::bail!(
            "Binaries installed, but daemon restart/version verification failed: {error}"
        );
    }

    Ok(())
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
            let suffix: String = random.iter().map(|b| format!("{b:02x}")).collect();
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
        note: "Exit desktop/TUI before upgrade; reopen the intended copy afterward. LIAN_UI_BIN and LIAN_TUI_BIN are preserved; separate copies are merged only when their bundle is shipped, never silently redirected.",
    })
}

fn update_separate_ui(desktop: &Path, destination: &Path, bin_dir: &Path) -> Result<()> {
    let destination = std::path::absolute(destination)?;
    let current = std::env::current_exe()?;
    anyhow::ensure!(
        destination != current
            && destination != bin_dir.join(if cfg!(windows) { "liand.exe" } else { "liand" }),
        "LIAN_UI_BIN points to a CLI/daemon binary, not a separate GUI"
    );
    #[cfg(target_os = "macos")]
    if destination.join("Contents/MacOS/Lian").is_file() {
        return replace_app_bundle(
            &desktop.join("Lian.app"),
            &destination,
            "separate native desktop",
        );
    }
    #[cfg(target_os = "windows")]
    let source = desktop.join("Lian/Lian.exe");
    #[cfg(not(target_os = "windows"))]
    let source = desktop.join("Lian/Lian");
    anyhow::ensure!(
        source.is_file(),
        "Downloaded desktop bundle has no compatible standalone GUI for {}",
        destination.display()
    );
    update_separate_runner(&source, &destination, bin_dir, "native desktop")
}

fn update_separate_runner(
    source: &Path,
    destination: &Path,
    bin_dir: &Path,
    component: &str,
) -> Result<()> {
    anyhow::ensure!(
        source.is_file(),
        "Downloaded archive has no compatible separate {component} runner"
    );
    let destination = std::path::absolute(destination)?;
    let current = std::env::current_exe()?;
    anyhow::ensure!(
        destination != current
            && destination != bin_dir.join(if cfg!(windows) { "liand.exe" } else { "liand" }),
        "Separate {component} override points at the CLI/daemon binary"
    );
    let source_dir = source.parent().unwrap();
    let dest_dir = destination
        .parent()
        .context("Separate runner has no parent directory")?;
    // Merge resources rather than replacing an arbitrary user-selected parent.
    // On Windows, detect a locked GUI before touching any resources.
    atomic_replace_binary(source, &destination)
        .with_context(|| format!("Quit the separate Lian {component} and retry"))?;
    for entry in std::fs::read_dir(source_dir)? {
        let entry = entry?;
        if entry.path() == source {
            continue;
        }
        let target = dest_dir.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            merge_bundled_dir(&entry.path(), &target)?;
        } else {
            anyhow::ensure!(
                !std::fs::symlink_metadata(&target).is_ok_and(|meta| meta.file_type().is_symlink()),
                "Refusing to follow a native resource symlink at {}",
                target.display()
            );
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn resolve_existing_parent(path: &Path) -> Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    let mut existing = absolute.as_path();
    let mut suffix = Vec::new();
    loop {
        match std::fs::canonicalize(existing) {
            Ok(mut resolved) => {
                for part in suffix.into_iter().rev() {
                    resolved.push(part);
                }
                return Ok(resolved);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                suffix.push(
                    existing
                        .file_name()
                        .context("Cannot resolve installation path")?
                        .to_os_string(),
                );
                existing = existing
                    .parent()
                    .context("Installation path has no existing parent")?;
            }
            Err(error) => return Err(error.into()),
        }
    }
}

fn ensure_builtin_destination(destination: &Path, user_spaces: &Path) -> Result<()> {
    let destination = resolve_existing_parent(destination)?;
    let user_spaces = resolve_existing_parent(user_spaces)?;
    anyhow::ensure!(!destination.starts_with(&user_spaces),
        "Built-in Spaces destination is inside user Spaces; refusing to overwrite user-created content");
    Ok(())
}

/// Overlay bundled content without deleting user files or following user symlinks.
fn merge_bundled_dir(src: &Path, dst: &Path) -> Result<()> {
    if let Ok(meta) = std::fs::symlink_metadata(dst) {
        anyhow::ensure!(
            meta.is_dir() && !meta.file_type().is_symlink(),
            "Refusing non-directory or symlink at {}",
            dst.display()
        );
    }
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        anyhow::ensure!(
            !entry.file_type()?.is_symlink(),
            "Refusing a bundled symlink in merge at {}",
            entry.path().display()
        );
        if entry.file_type()?.is_dir() {
            merge_bundled_dir(&entry.path(), &target)?;
        } else {
            if let Ok(meta) = std::fs::symlink_metadata(&target) {
                anyhow::ensure!(
                    meta.is_file() && !meta.file_type().is_symlink(),
                    "Refusing non-file or symlink at {}",
                    target.display()
                );
            }
            std::fs::copy(entry.path(), &target)
                .with_context(|| format!("Failed to update bundled file {}", target.display()))?;
        }
    }
    Ok(())
}

async fn verify_daemon_version(expected: &str) -> Result<String> {
    let info = super::load_daemon_info().context("Restarted daemon did not publish metadata")?;
    let client = super::api_client(1500)?;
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

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    let mut hex = String::with_capacity(64);
    for b in digest.as_ref() {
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

struct StagedBinary {
    destination: PathBuf,
    staging: PathBuf,
    backup: PathBuf,
    had_original: bool,
    replaced: bool,
    keep_backup: bool,
}

impl StagedBinary {
    fn new(source: &Path, destination: &Path) -> Result<Self> {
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
        let staged = Self {
            destination: destination.to_owned(),
            staging,
            backup,
            had_original: destination.exists(),
            replaced: false,
            keep_backup: false,
        };
        std::fs::copy(source, &staged.staging)
            .with_context(|| format!("Failed to stage binary to {}", staged.staging.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&staged.staging, std::fs::Permissions::from_mode(0o755))?;
        }
        std::fs::OpenOptions::new()
            .write(true)
            .open(&staged.staging)?
            .sync_all()?;
        if staged.had_original {
            anyhow::ensure!(
                destination.is_file(),
                "Binary destination is not a file: {}",
                destination.display()
            );
            std::fs::copy(destination, &staged.backup)
                .with_context(|| format!("Failed to back up {}", destination.display()))?;
        }
        Ok(staged)
    }

    fn validate_executable(&self, source: &Path) -> Result<()> {
        // liand has no --version switch: executing it here would start a second
        // daemon. Validate the copied bytes and host executable format instead.
        let bytes = std::fs::read(&self.staging)?;
        let original = std::fs::read(source)?;
        anyhow::ensure!(
            sha256_hex(&bytes) == sha256_hex(&original),
            "Staged binary integrity check failed: {}",
            self.staging.display()
        );
        #[cfg(target_os = "linux")]
        let valid = bytes.starts_with(b"\x7fELF");
        #[cfg(windows)]
        let valid = bytes.starts_with(b"MZ");
        #[cfg(target_os = "macos")]
        let valid = matches!(
            bytes.get(..4),
            Some(
                [0xfe, 0xed, 0xfa, 0xce]
                    | [0xce, 0xfa, 0xed, 0xfe]
                    | [0xfe, 0xed, 0xfa, 0xcf]
                    | [0xcf, 0xfa, 0xed, 0xfe]
                    | [0xca, 0xfe, 0xba, 0xbe]
                    | [0xbe, 0xba, 0xfe, 0xca]
            )
        );
        anyhow::ensure!(
            valid,
            "Staged binary is not a native executable for this platform: {}",
            self.staging.display()
        );
        Ok(())
    }

    fn replace(&mut self) -> Result<()> {
        #[cfg(windows)]
        if self.had_original {
            // A running Windows CLI cannot be overwritten/deleted, but can be
            // renamed. The .bak is a separate, unlocked recovery copy.
            let old = self.destination.with_extension("old.exe");
            if old.exists() {
                std::fs::remove_file(&old)?;
            }
            std::fs::rename(&self.destination, &old)
                .with_context(|| format!("Failed to move {} aside", self.destination.display()))?;
            self.replaced = true;
            self.keep_backup = true;
        }
        std::fs::rename(&self.staging, &self.destination)
            .with_context(|| format!("Failed to replace {}", self.destination.display()))?;
        self.replaced = true;
        self.keep_backup = true;
        Ok(())
    }

    fn restore(&mut self) -> Result<()> {
        if !self.replaced {
            return Ok(());
        }
        if self.had_original {
            #[cfg(windows)]
            if self.destination.exists() {
                std::fs::remove_file(&self.destination)?;
            }
            std::fs::rename(&self.backup, &self.destination).with_context(|| {
                format!(
                    "Restore {} manually from {}",
                    self.destination.display(),
                    self.backup.display()
                )
            })?;
        } else if self.destination.exists() {
            std::fs::remove_file(&self.destination)?;
        }
        self.replaced = false;
        self.keep_backup = false;
        Ok(())
    }

    fn commit(&mut self) {
        self.keep_backup = false;
        let _ = std::fs::remove_file(&self.backup);
    }
}

impl Drop for StagedBinary {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.staging);
        if !self.keep_backup {
            let _ = std::fs::remove_file(&self.backup);
        }
    }
}

fn replace_staged_pair(first: &mut StagedBinary, second: &mut StagedBinary) -> Result<()> {
    let replacement = first.replace().and_then(|_| second.replace());
    if let Err(error) = replacement {
        // Restore both, even if restoring the second fails. Always restore liand
        // before the caller restarts it; retain .bak on any failed restoration.
        let second_restore = second.restore();
        let first_restore = first.restore();
        if second_restore.is_err() || first_restore.is_err() {
            anyhow::bail!("Binary replacement failed: {error:#}; rollback: liand={first_restore:?}, lian={second_restore:?}");
        }
        return Err(error).context("Binary replacement failed; previous binaries restored");
    }
    first.commit();
    second.commit();
    Ok(())
}

fn atomic_replace_binary(src: &Path, dest: &Path) -> Result<()> {
    let mut staged = StagedBinary::new(src, dest)?;
    if let Err(error) = staged.replace() {
        staged.restore()?;
        return Err(error);
    }
    staged.commit();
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

fn replace_app_bundle(src: &Path, dst: &Path, component: &str) -> Result<()> {
    let staging = dst.with_extension(format!("new-{}", std::process::id()));
    let backup = dst.with_extension(format!("old-{}", std::process::id()));
    anyhow::ensure!(
        !staging.exists() && !backup.exists(),
        "{component} upgrade staging or backup already exists; inspect {} and {} before retrying",
        staging.display(),
        backup.display()
    );
    if let Err(error) = copy_dir_recursive(src, &staging) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(error).with_context(|| format!("Failed to stage the Lian {component} package"));
    }
    if dst.exists() {
        if let Err(error) = std::fs::rename(dst, &backup) {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(error)
                .with_context(|| format!("Quit the Lian {component} app and retry the upgrade"));
        }
    }
    if let Err(error) = std::fs::rename(&staging, dst) {
        let _ = std::fs::remove_dir_all(&staging);
        if backup.exists() {
            if let Err(restore_error) = std::fs::rename(&backup, dst) {
                anyhow::bail!("Lian {component} installation failed ({error}); restoring the previous app also failed ({restore_error}). Recover the previous app from {} to {}", backup.display(), dst.display());
            }
        }
        return Err(error)
            .with_context(|| format!("Failed to install the Lian {component} package"));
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
