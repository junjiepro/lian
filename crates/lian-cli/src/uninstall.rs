use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use lian_core::DaemonInfo;
use serde_json::{json, Value};

const RECEIPT: &str = ".lian-install.json";
const LIMIT: u64 = 512 * 1024;
const MAX_FILES: usize = 4096;
const REGISTRY: &str = ".lian-installations";
const MAX_REFERENCES: usize = 64;

fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .context("Missing installation field")
}

fn path_text(path: &Path) -> Result<&str> {
    let value = path.to_str().context("Installation paths must be UTF-8")?;
    anyhow::ensure!(
        value.len() <= 2048 && !value.chars().any(char::is_control),
        "Invalid installation path"
    );
    Ok(value)
}

fn inspect(path: &Path) -> Result<()> {
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(meta) => {
                let link = meta.file_type().is_symlink();
                #[cfg(windows)]
                let link = {
                    use std::os::windows::fs::MetadataExt;
                    link || meta.file_attributes() & 0x400 != 0
                };
                anyhow::ensure!(
                    !link && (ancestor == path || meta.is_dir()),
                    "Unsafe installation ancestor: {}",
                    ancestor.display()
                );
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn absolute(path: &Path) -> Result<PathBuf> {
    path_text(path)?;
    anyhow::ensure!(
        !path
            .components()
            .any(|part| matches!(part, Component::ParentDir)),
        "Parent traversal is not an installation path"
    );
    let path = std::path::absolute(path)?;
    inspect(&path)?;
    Ok(path)
}

fn root(path: &Path) -> Result<PathBuf> {
    let path = absolute(path)?;
    anyhow::ensure!(
        path.parent().is_some() && path.components().count() > 1,
        "Refusing an installation at a filesystem root"
    );
    if let Some(home) = dirs::home_dir() {
        anyhow::ensure!(
            path != std::path::absolute(home)?,
            "Refusing an installation root equal to HOME"
        );
    }
    Ok(if path.exists() {
        fs::canonicalize(path)?
    } else {
        // Missing roots must keep their canonical representation after mkdir.
        let ancestor = path
            .ancestors()
            .skip(1)
            .find(|ancestor| ancestor.exists())
            .context("Missing existing installation ancestor")?;
        fs::canonicalize(ancestor)?.join(path.strip_prefix(ancestor)?)
    })
}

fn relative(value: &str) -> Result<&Path> {
    let path = Path::new(value);
    path_text(path)?;
    anyhow::ensure!(
        !value.is_empty()
            && !value.contains([':', '\\'])
            && path
                .components()
                .all(|part| matches!(part, Component::Normal(_))),
        "Invalid relative installation path"
    );
    Ok(path)
}

fn roots(value: &Value) -> Result<(PathBuf, PathBuf)> {
    let bin = root(Path::new(text(value, "bin_dir")?))?;
    let data = root(Path::new(text(value, "data_dir")?))?;
    anyhow::ensure!(
        !bin.starts_with(&data) && !data.starts_with(&bin),
        "Installation binary and data roots must be separate"
    );
    Ok((bin, data))
}

fn target(value: &Value, entry: &Value) -> Result<PathBuf> {
    let (bin, data) = roots(value)?;
    let name = text(entry, "path")?;
    let relative = relative(name)?;
    let base = match text(entry, "root")? {
        "bin" => {
            anyhow::ensure!(
                matches!(name, "lian" | "liand" | "lian.exe" | "liand.exe")
                    || name.starts_with("spaces/"),
                "Unrecognized binary installation file"
            );
            bin
        }
        "data" => {
            anyhow::ensure!(
                ["plugins/", "web/", "desktop/", "tui/"]
                    .iter()
                    .any(|prefix| name.starts_with(prefix)),
                "User data is not an installation file"
            );
            data
        }
        _ => anyhow::bail!("Unknown installation root"),
    };
    let path = base.join(relative);
    inspect(&path)?;
    Ok(path)
}

fn bounded(path: &Path, limit: u64) -> Result<Option<Vec<u8>>> {
    inspect(path)?;
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    anyhow::ensure!(
        meta.is_file() && meta.len() <= limit,
        "Invalid bounded file: {}",
        path.display()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        anyhow::ensure!(
            meta.uid() == unsafe { libc::geteuid() },
            "Installation metadata belongs to another user"
        );
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() as u64 <= limit, "File grew beyond its limit");
    Ok(Some(bytes))
}

fn private_file(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(windows)]
    windows::restrict(path)?;
    Ok(())
}

fn write_private(path: &Path, bytes: &[u8], previous: Option<&[u8]>) -> Result<()> {
    anyhow::ensure!(
        bytes.len() as u64 <= LIMIT,
        "Installation metadata is too large"
    );
    inspect(path)?;
    let parent = path.parent().context("Missing installation parent")?;
    fs::create_dir_all(parent)?;
    inspect(parent)?;
    let temp = parent.join(format!(".lian-write-{}.tmp", std::process::id()));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    let result = (|| -> Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        private_file(&temp)?;
        anyhow::ensure!(
            bounded(path, LIMIT)?.as_deref() == previous,
            "Installation metadata changed; refusing to overwrite it"
        );
        rename(&temp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

fn rename(source: &Path, destination: &Path) -> Result<()> {
    #[cfg(windows)]
    return windows::replace(source, destination);
    #[cfg(not(windows))]
    {
        fs::rename(source, destination)?;
        Ok(())
    }
}

fn digest(path: &Path) -> Result<(u64, String)> {
    inspect(path)?;
    let meta = fs::symlink_metadata(path)?;
    anyhow::ensure!(
        meta.is_file() && meta.len() <= 256 * 1024 * 1024,
        "Invalid installed file: {}",
        path.display()
    );
    let mut context = ring::digest::Context::new(&ring::digest::SHA256);
    let mut file = fs::File::open(path)?;
    let mut count = 0u64;
    let mut buffer = [0u8; 8192];
    loop {
        let size = file.read(&mut buffer)?;
        if size == 0 {
            break;
        }
        count += size as u64;
        anyhow::ensure!(
            count <= 256 * 1024 * 1024,
            "Installed file grew beyond its limit"
        );
        context.update(&buffer[..size]);
    }
    anyhow::ensure!(count == meta.len(), "Installed file changed while hashing");
    let digest = context.finish();
    Ok((count, super::upgrade::digest_hex(digest.as_ref())))
}

pub(crate) fn matches(path: &Path, entry: &Value) -> bool {
    digest(path).is_ok_and(|(size, hash)| {
        entry.get("size").and_then(Value::as_u64) == Some(size)
            && entry.get("sha256").and_then(Value::as_str) == Some(hash.as_str())
    })
}

fn files(value: &Value) -> Result<&Vec<Value>> {
    let entries = value
        .get("files")
        .and_then(Value::as_array)
        .context("Missing installation inventory")?;
    anyhow::ensure!(
        entries.len() <= MAX_FILES,
        "Installation inventory is too large"
    );
    Ok(entries)
}

fn unique_paths(paths: &mut [PathBuf]) -> Result<()> {
    paths.sort_unstable();
    anyhow::ensure!(
        paths.windows(2).all(|pair| pair[0] != pair[1]),
        "Duplicate ownership path"
    );
    Ok(())
}

fn receipt(bin: &Path) -> Result<Option<(Value, Vec<u8>)>> {
    let Some(raw) = bounded(&bin.join(RECEIPT), LIMIT)? else {
        return Ok(None);
    };
    let mut value: Value = serde_json::from_slice(&raw)?;
    anyhow::ensure!(
        text(&value, "schema")? == "lian.install/v1",
        "Unknown installation receipt schema"
    );
    let (recorded, _) = roots(&value)?;
    anyhow::ensure!(
        recorded == bin,
        "Installation receipt belongs to another binary root"
    );
    let id = text(&value, "id")?;
    anyhow::ensure!(
        id.len() == 16 && id.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "Invalid installation ID"
    );
    let mut seen = Vec::new();
    for entry in files(&value)? {
        fields(entry, &["root", "path", "size", "sha256"])?;
        seen.push(target(&value, entry)?);
        validate_hash(entry)?;
    }
    unique_paths(&mut seen)?;
    let directories = value
        .get("dirs")
        .and_then(Value::as_array)
        .context("Missing directory ownership inventory")?;
    anyhow::ensure!(
        directories.len() <= MAX_FILES,
        "Invalid directory ownership inventory"
    );
    let mut seen = directories
        .iter()
        .map(|entry| directory(&value, entry))
        .collect::<Result<Vec<_>>>()?;
    unique_paths(&mut seen)?;
    validate_effects(&value)?;
    value["_read_hash"] = json!(super::upgrade::sha256_hex(&raw));
    Ok(Some((value, raw)))
}

fn effect_path(value: &Value) -> Result<PathBuf> {
    let path = Path::new(text(value, "path")?);
    anyhow::ensure!(path.is_absolute(), "Owned effect path is not absolute");
    absolute(path)
}

fn fields(value: &Value, allowed: &[&str]) -> Result<()> {
    let object = value
        .as_object()
        .context("Invalid installation ownership object")?;
    anyhow::ensure!(
        object.keys().all(|key| allowed.contains(&key.as_str())),
        "Unknown installation ownership field"
    );
    Ok(())
}

fn validate_hash(value: &Value) -> Result<()> {
    let hash = text(value, "sha256")?;
    anyhow::ensure!(
        hash.len() == 64
            && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            && value
                .get("size")
                .and_then(Value::as_u64)
                .is_some_and(|size| size <= 256 * 1024 * 1024),
        "Invalid owned-file digest"
    );
    Ok(())
}

#[cold]
#[inline(never)]
fn validate_effects(value: &Value) -> Result<()> {
    let object = value
        .as_object()
        .context("Installation receipt is not an object")?;
    anyhow::ensure!(
        object.keys().all(|key| matches!(
            key.as_str(),
            "schema"
                | "id"
                | "bin_dir"
                | "data_dir"
                | "origin"
                | "files"
                | "dirs"
                | "profile"
                | "launcher"
                | "hooks"
                | "hook_mode"
                | "hook_marker"
                | "windows"
                | "service"
                | "daemon"
                | "backups"
        )),
        "Unknown installation receipt field"
    );
    anyhow::ensure!(
        matches!(
            text(value, "origin")?,
            "manual" | "release" | "source" | "homebrew" | "scoop" | "winget" | "aur" | "nix"
        ),
        "Unknown installation origin"
    );
    let (bin, data) = roots(value)?;
    let cli = bin.join(if cfg!(windows) { "lian.exe" } else { "lian" });
    let id = text(value, "id")?;
    if let Some(profile) = value.get("profile") {
        fields(profile, &["path", "block"])?;
        let path = effect_path(profile)?;
        let fish = path.file_name().and_then(|name| name.to_str())
            == Some(format!("lian-{id}.fish").as_str());
        anyhow::ensure!(
            fish || matches!(
                path.file_name().and_then(|name| name.to_str()),
                Some(".profile" | ".zprofile" | ".bash_profile")
            ),
            "Unknown owned profile"
        );
        anyhow::ensure!(
            text(profile, "block")? == profile_block(value, fish)?,
            "Invalid owned profile block"
        );
    }
    if let Some(launcher) = value.get("launcher") {
        fields(launcher, &["path", "size", "sha256"])?;
        let path = effect_path(launcher)?;
        let name = if cfg!(windows) {
            format!("Lian-{id}.lnk")
        } else if cfg!(target_os = "linux") {
            format!("lian-{id}.desktop")
        } else {
            format!("Lian-{id}.command")
        };
        anyhow::ensure!(
            path.file_name().and_then(|name| name.to_str()) == Some(name.as_str()),
            "Unknown owned launcher"
        );
        validate_hash(launcher)?;
    }
    if let Some(entries) = value.get("hooks") {
        let entries = entries
            .as_array()
            .context("Invalid Hook ownership inventory")?;
        anyhow::ensure!(entries.len() <= 8, "Too many owned Hook configurations");
        let command = format!(
            "{}{} --data-dir {} hook claude-code",
            if cfg!(windows) { "& " } else { "" },
            super::hook_shell_quote(path_text(&cli)?),
            super::hook_shell_quote(path_text(&data)?)
        );
        let mut seen = Vec::new();
        for entry in entries {
            fields(entry, &["path", "nodes"])?;
            let path = effect_path(entry)?;
            seen.push(path.clone());
            let nodes = entry.get("nodes").context("Missing owned Hook nodes")?;
            if let Some(events) = nodes.as_object() {
                anyhow::ensure!(
                    path.file_name().and_then(|name| name.to_str()) == Some("settings.json")
                        && events.len() <= 11,
                    "Unknown owned Hook configuration"
                );
                for (event, node) in events {
                    fields(node, &["type", "command", "shell", "timeout", "async"])?;
                    if let Some(shell) = node.get("shell") {
                        anyhow::ensure!(
                            shell.as_str()
                                == Some(if cfg!(windows) { "powershell" } else { "bash" }),
                            "Invalid owned Hook shell"
                        );
                    }
                    anyhow::ensure!(
                        matches!(
                            event.as_str(),
                            "SessionStart"
                                | "UserPromptSubmit"
                                | "PreToolUse"
                                | "PostToolUse"
                                | "PostToolUseFailure"
                                | "PreCompact"
                                | "PostCompact"
                                | "PermissionRequest"
                                | "Notification"
                                | "Stop"
                                | "SessionEnd"
                        ),
                        "Unknown owned Hook event"
                    );
                    let actual = text(node, "command")?;
                    let native = event == "PermissionRequest"
                        && (actual == format!("{command} --wait --timeout-secs 115")
                            || actual == format!("{command} --wait --timeout-secs 110"));
                    anyhow::ensure!(
                        actual == command || native,
                        "Hook node belongs to another installation"
                    );
                    anyhow::ensure!(
                        text(node, "type")? == "command"
                            && node
                                .get("timeout")
                                .and_then(Value::as_u64)
                                .is_some_and(|timeout| timeout <= 120)
                            && node.get("async").and_then(Value::as_bool).is_some(),
                        "Invalid owned Hook node"
                    );
                }
            } else {
                let args = nodes.as_array().context("Invalid owned notify argv")?;
                let expected = [
                    path_text(&cli)?,
                    "--data-dir",
                    path_text(&data)?,
                    "hook",
                    "codex",
                ];
                anyhow::ensure!(
                    path.file_name().and_then(|name| name.to_str()) == Some("config.toml")
                        && args.len() == expected.len()
                        && args
                            .iter()
                            .zip(expected)
                            .all(|(arg, expected)| arg.as_str() == Some(expected)),
                    "Notify argv belongs to another installation"
                );
            }
        }
        unique_paths(&mut seen)?;
    }
    if let Some(mode) = value.get("hook_mode") {
        anyhow::ensure!(
            matches!(mode.as_str(), Some("direct" | "plugin"))
                && value.get("hook_marker").is_some(),
            "Invalid Hook ownership mode"
        );
    }
    if let Some(marker) = value.get("hook_marker") {
        fields(marker, &["path", "size", "sha256"])?;
        anyhow::ensure!(
            effect_path(marker)? == hook_marker(&cli, &data)?
                && matches!(text(value, "hook_mode")?, "direct" | "plugin"),
            "Invalid Hook ownership marker scope"
        );
        validate_hash(marker)?;
    }
    if let Some(environment) = value.get("windows") {
        fields(
            environment,
            &["path_added", "path_entry", "data_previous", "data_written"],
        )?;
        #[cfg(windows)]
        for (field, root) in [("path_entry", &bin), ("data_written", &data)] {
            if let Some(entry) = environment.get(field) {
                anyhow::ensure!(
                    entry.as_str() == Some(windows::shell_path(root)?.as_str()),
                    "Invalid owned Windows environment spelling"
                );
            }
        }
        anyhow::ensure!(
            cfg!(windows)
                && environment
                    .get("path_added")
                    .and_then(Value::as_bool)
                    .is_some(),
            "Invalid owned Windows environment entry"
        );
        let previous = environment
            .get("data_previous")
            .context("Missing previous data-dir value")?;
        if let Some(previous) = previous.as_str() {
            let path = Path::new(previous);
            anyhow::ensure!(
                path.is_absolute(),
                "Previous data-dir value is not an absolute path"
            );
            path_text(path)?;
        } else {
            anyhow::ensure!(previous.is_null(), "Invalid previous data-dir value");
        }
    }
    if let Some(service) = value.get("service") {
        fields(
            service,
            if cfg!(windows) {
                &["windows_xml", "binary"]
            } else {
                &["path", "binary", "size", "sha256"]
            },
        )?;
        anyhow::ensure!(
            text(service, "binary")?
                == path_text(&bin.join(if cfg!(windows) { "liand.exe" } else { "liand" }))?,
            "Service binary belongs to another installation"
        );
        if cfg!(windows) {
            anyhow::ensure!(
                text(service, "windows_xml")?.len() <= 64 * 1024,
                "Windows task ownership is too large"
            );
        } else {
            let path = effect_path(service)?;
            anyhow::ensure!(
                matches!(
                    path.file_name().and_then(|name| name.to_str()),
                    Some("liand.service" | "dev.lian.liand.plist")
                ),
                "Unknown owned service path"
            );
            validate_hash(service)?;
        }
    }
    if let Some(daemon) = value.get("daemon") {
        fields(daemon, &["pid", "start", "node_id"])?;
        anyhow::ensure!(
            daemon
                .get("pid")
                .and_then(Value::as_u64)
                .is_some_and(|pid| pid > 1 && pid <= u32::MAX as u64)
                && daemon
                    .get("start")
                    .and_then(Value::as_u64)
                    .is_some_and(|start| start > 0)
                && !text(daemon, "node_id")?.is_empty()
                && text(daemon, "node_id")?.len() <= 128,
            "Invalid daemon start identity"
        );
    }
    if let Some(backups) = value.get("backups") {
        let backups = backups
            .as_array()
            .context("Invalid recovery backup inventory")?;
        anyhow::ensure!(backups.len() <= 8, "Too many recovery backups");
        let mut paths = Vec::new();
        for entry in backups {
            fields(entry, &["path", "size", "sha256"])?;
            validate_hash(entry)?;
            paths.push(backup_path(value, entry)?);
        }
        unique_paths(&mut paths)?;
    }
    Ok(())
}

fn check_current(value: &Value) -> Result<Option<Vec<u8>>> {
    let previous = bounded(&roots(value)?.0.join(RECEIPT), LIMIT)?;
    let expected = previous
        .as_ref()
        .map(|bytes| super::upgrade::sha256_hex(bytes));
    anyhow::ensure!(
        value.get("_read_hash").and_then(Value::as_str) == expected.as_deref(),
        "Installation receipt changed during this operation"
    );
    Ok(previous)
}

fn receipt_bytes(value: &Value) -> Result<Vec<u8>> {
    let mut stored = value.clone();
    stored.as_object_mut().unwrap().remove("_read_hash");
    let bytes = serde_json::to_vec(&stored)?;
    anyhow::ensure!(
        bytes.len() as u64 <= LIMIT,
        "Full prospective installation receipt is too large"
    );
    Ok(bytes)
}

fn save(value: &mut Value) -> Result<()> {
    let (bin, _) = roots(value)?;
    let path = bin.join(RECEIPT);
    let previous = check_current(value)?;
    let bytes = receipt_bytes(value)?;
    write_private(&path, &bytes, previous.as_deref())?;
    value["_read_hash"] = json!(super::upgrade::sha256_hex(&bytes));
    Ok(())
}

pub(crate) fn manager(bin: &Path) -> Option<String> {
    for path in [
        bin.join(".lian-manager"),
        bin.parent()?.join("share/lian/.lian-manager"),
    ] {
        if let Ok(Some(bytes)) = bounded(&path, 256) {
            return Some(
                String::from_utf8_lossy(&bytes)
                    .trim()
                    .chars()
                    .take(64)
                    .collect(),
            );
        }
        if fs::symlink_metadata(path).is_ok() {
            return Some("unknown package owner".into());
        }
    }
    if let Ok(value) = std::env::var("LIAN_INSTALL_MANAGER") {
        if !value.trim().is_empty() {
            return Some(value.chars().take(64).collect());
        }
    }
    let path = bin
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    [
        "/nix/store/",
        "/cellar/",
        "/scoop/apps/",
        "/winget/packages/",
    ]
    .iter()
    .find(|part| path.contains(**part))
    .map(|_| "package store".into())
}

fn own_entry<'a>(value: &'a Value, entry: &Value) -> Option<&'a Value> {
    value
        .get("files")?
        .as_array()?
        .iter()
        .find(|old| old.get("root") == entry.get("root") && old.get("path") == entry.get("path"))
}

fn directory(value: &Value, entry: &Value) -> Result<PathBuf> {
    fields(entry, &["root", "path"])?;
    let (bin, data) = roots(value)?;
    let name = text(entry, "path")?;
    let path = relative(name)?;
    let base = match text(entry, "root")? {
        "bin" if name == "spaces" || name.starts_with("spaces/") => bin,
        "data"
            if ["plugins", "web", "desktop", "tui"]
                .iter()
                .any(|prefix| name == *prefix || name.starts_with(&format!("{prefix}/"))) =>
        {
            data
        }
        _ => anyhow::bail!("Unrecognized owned directory"),
    };
    let path = base.join(path);
    inspect(&path)?;
    Ok(path)
}

fn track_dirs(paths: &[PathBuf], value: &mut Value, bin: &Path, data: &Path) -> Result<()> {
    let mut missing = Vec::new();
    for path in paths {
        inspect(path)?;
        missing.extend(
            path.ancestors()
                .take_while(|ancestor| !ancestor.exists())
                .filter(|path| {
                    (*path != bin && path.starts_with(bin))
                        || (*path != data && path.starts_with(data))
                })
                .map(Path::to_path_buf),
        );
    }
    if missing.is_empty() {
        return Ok(());
    }
    let mut directories = value["dirs"]
        .as_array()
        .context("Missing directory inventory")?
        .iter()
        .map(|entry| directory(value, entry))
        .collect::<Result<Vec<_>>>()?;
    directories.extend(missing);
    directories.sort_unstable();
    directories.dedup();
    anyhow::ensure!(
        directories.len() <= MAX_FILES,
        "Directory inventory is too large"
    );
    let mut entries = Vec::new();
    for directory in directories {
        let (kind, base) = if directory.starts_with(bin) {
            ("bin", bin)
        } else {
            ("data", data)
        };
        let name = path_text(directory.strip_prefix(base)?)?;
        #[cfg(windows)]
        let name = name.replace('\\', "/");
        entries.push(json!({"root":kind,"path":name}));
    }
    value["dirs"] = json!(entries);
    Ok(())
}

fn mkdir(path: &Path, value: &mut Value, bin: &Path, data: &Path) -> Result<()> {
    track_dirs(&[path.to_owned()], value, bin, data)?;
    fs::create_dir_all(path)?;
    inspect(path)
}

fn copy_checked(
    source: &Path,
    destination: &Path,
    expected: Option<&Value>,
    next: &Value,
    id: &str,
) -> Result<()> {
    inspect(destination)?;
    if destination.exists() {
        anyhow::ensure!(
            expected.is_some_and(|entry| matches(destination, entry)),
            "Destination changed before replacement: {}",
            destination.display()
        );
    }
    let temp = destination.with_file_name(format!(".lian-copy-{id}-{}", std::process::id()));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    let mut output = options.open(&temp)?;
    let result = (|| -> Result<()> {
        inspect(source)?;
        let size = next
            .get("size")
            .and_then(Value::as_u64)
            .context("Missing planned file size")?;
        std::io::copy(&mut fs::File::open(source)?.take(size + 1), &mut output)?;
        output.sync_all()?;
        drop(output);
        fs::set_permissions(&temp, fs::metadata(source)?.permissions())?;
        anyhow::ensure!(
            matches(&temp, next),
            "Source changed while staging its checked copy"
        );
        inspect(destination)?;
        if destination.exists() {
            anyhow::ensure!(
                expected.is_some_and(|entry| matches(destination, entry)),
                "Destination changed during replacement"
            );
        }
        rename(&temp, destination)
    })();
    if result.is_err() && matches(&temp, next) {
        let _ = fs::remove_file(&temp);
    }
    result.with_context(|| {
        format!(
            "Checked copy failed; retain/inspect any partial or changed stage at {}",
            temp.display()
        )
    })
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn profile_block(value: &Value, fish: bool) -> Result<String> {
    let (bin, data) = roots(value)?;
    let id = text(value, "id")?;
    Ok(if fish {
        format!("# >>> lian:{id} >>>\nif not contains -- {} $PATH\n    set -gx PATH {} $PATH\nend\nset -gx LIAN_DATA_DIR {}\n# <<< lian:{id} <<<\n", shell_quote(path_text(&bin)?), shell_quote(path_text(&bin)?), shell_quote(path_text(&data)?))
    } else {
        format!("# >>> lian:{id} >>>\ncase \":$PATH:\" in *:{}:*) ;; *) export PATH={}:\"$PATH\" ;; esac\nexport LIAN_DATA_DIR={}\n# <<< lian:{id} <<<\n", shell_quote(path_text(&bin)?), shell_quote(path_text(&bin)?), shell_quote(path_text(&data)?))
    })
}

fn profile(value: &mut Value, write: bool) -> Result<()> {
    #[cfg(windows)]
    {
        return windows::install_environment(value, write);
    }
    #[cfg(not(windows))]
    {
        let home = dirs::home_dir().context("Cannot find HOME")?;
        let shell = std::env::var("SHELL").unwrap_or_default();
        let fish = shell.ends_with("fish");
        let path = if fish {
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or(home.join(".config"))
                .join(format!("fish/conf.d/lian-{}.fish", text(value, "id")?))
        } else if shell.ends_with("zsh") {
            home.join(".zprofile")
        } else if shell.ends_with("bash") && home.join(".bash_profile").is_file() {
            home.join(".bash_profile")
        } else {
            home.join(".profile")
        };
        inspect(&path)?;
        let id = text(value, "id")?;
        let block = profile_block(value, fish)?;
        let previous = super::read_setup_config(&path)?;
        let mut content = previous.clone().unwrap_or_default();
        if let Some(old) = value.get("profile") {
            if old.get("path").and_then(Value::as_str) == path.to_str()
                && old
                    .get("block")
                    .and_then(Value::as_str)
                    .is_some_and(|old| content.matches(old).count() == 1)
            {
                content = content.replacen(text(old, "block")?, &block, 1);
            } else {
                anyhow::bail!("Owned profile block changed; inspect it before reinstalling");
            }
        } else {
            anyhow::ensure!(
                !content.contains(&format!("# >>> lian:{id} >>>")),
                "Unowned profile marker requires inspection"
            );
            if !content.is_empty() && !content.ends_with('\n') {
                content.push('\n');
            }
            content.push_str(&block);
        }
        value["profile"] = json!({"path":path_text(&path)?,"block":block});
        receipt_bytes(value)?;
        if write {
            super::write_setup_config(&path, previous.as_deref(), &content)?;
        }
        Ok(())
    }
}

#[cold]
#[inline(never)]
fn launcher(value: &mut Value, write: bool, prepared: Option<&PreparedInstall>) -> Result<()> {
    let (bin, data) = roots(value)?;
    #[cfg(target_os = "macos")]
    let native = data.join("desktop/Lian.app/Contents");
    #[cfg(not(target_os = "macos"))]
    let native = data.join("desktop/Lian");
    #[cfg(target_os = "macos")]
    let runner = native.join("MacOS/Lian");
    #[cfg(not(target_os = "macos"))]
    let runner = native.join(if cfg!(windows) { "Lian.exe" } else { "Lian" });
    #[cfg(target_os = "macos")]
    let resources = native.join("Resources/nsh");
    #[cfg(not(target_os = "macos"))]
    let resources = native.join("nsh");
    let mut sources = Vec::new();
    for destination in [
        runner,
        resources.join("app.json"),
        resources.join("bundle.nshc"),
    ] {
        let Some(entry) = files(value)?
            .iter()
            .find(|entry| target(value, entry).ok().as_deref() == Some(destination.as_path()))
        else {
            return Ok(());
        };
        let source = prepared
            .and_then(|prepared| {
                prepared
                    .work
                    .iter()
                    .find(|(_, path, _, _)| *path == destination)
                    .map(|(source, _, _, _)| source)
            })
            .unwrap_or(&destination);
        if !source.is_file() {
            return Ok(());
        }
        anyhow::ensure!(
            matches(source, entry),
            "Desktop source changed before launcher planning"
        );
        sources.push(source.to_owned());
    }
    let metadata: Value =
        serde_json::from_slice(&bounded(&sources[1], LIMIT)?.context("Missing native metadata")?)?;
    anyhow::ensure!(
        metadata.get("id").and_then(Value::as_str) == Some("dev.lian.app"),
        "Unexpected desktop application identity"
    );
    #[cfg(windows)]
    return windows::install_launcher(value, &bin, write);
    #[cfg(not(windows))]
    {
        let home = dirs::home_dir().context("Cannot find HOME")?;
        #[cfg(target_os = "linux")]
        let path = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or(home.join(".local/share"))
            .join(format!("applications/lian-{}.desktop", text(value, "id")?));
        #[cfg(not(target_os = "linux"))]
        let path = home.join(format!("Applications/Lian-{}.command", text(value, "id")?));
        #[cfg(target_os = "linux")]
        let content = format!("[Desktop Entry]\nType=Application\nName=Lian\nComment=Local task and agent status\nExec={} --data-dir {} ui\nTerminal=false\nCategories=Development;\n", desktop_quote(path_text(&bin.join("lian"))?), desktop_quote(path_text(&data)?));
        #[cfg(not(target_os = "linux"))]
        let content = format!(
            "#!/bin/sh\nexec {} --data-dir {} ui\n",
            shell_quote(path_text(&bin.join("lian"))?),
            shell_quote(path_text(&data)?)
        );
        inspect(&path)?;
        let previous = bounded(&path, LIMIT)?;
        if previous.is_some() {
            anyhow::ensure!(
                value.get("launcher").is_some_and(|old| matches(&path, old)),
                "Unowned or changed launcher requires inspection"
            );
        }
        value["launcher"] = json!({"path":path_text(&path)?,"size":content.len(),"sha256":super::upgrade::sha256_hex(content.as_bytes())});
        receipt_bytes(value)?;
        if write {
            write_private(&path, content.as_bytes(), previous.as_deref())?;
            #[cfg(not(target_os = "linux"))]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn desktop_quote(value: &str) -> String {
    format!(
        "\"{}\"",
        value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('`', "\\`")
            .replace('$', "\\$")
            .replace('%', "%%")
    )
}

fn reference(value: &Value) -> Result<PathBuf> {
    Ok(roots(value)?
        .1
        .join(REGISTRY)
        .join(format!("{}.json", text(value, "id")?)))
}

fn reference_bytes(value: &Value) -> Result<Vec<u8>> {
    Ok(serde_json::to_vec(
        &json!({"schema":"lian.install-reference/v1","id":text(value,"id")?,"bin_dir":text(value,"bin_dir")?}),
    )?)
}

fn check_reference(value: &Value) -> Result<(PathBuf, Vec<u8>, Option<Vec<u8>>)> {
    let path = reference(value)?;
    let parent = path.parent().unwrap();
    inspect(parent)?;
    let data = reference_bytes(value)?;
    let previous = bounded(&path, 8192)?;
    anyhow::ensure!(
        previous.as_ref().is_none_or(|bytes| *bytes == data),
        "Shared installation reference changed; inspect it before retrying"
    );
    if parent.exists() {
        let count = fs::read_dir(parent)?.take(MAX_REFERENCES + 1).count();
        anyhow::ensure!(
            count < MAX_REFERENCES || (count == MAX_REFERENCES && previous.is_some()),
            "Too many shared installation references"
        );
    }
    Ok((path, data, previous))
}

fn register_reference(value: &Value) -> Result<()> {
    let (path, data, previous) = check_reference(value)?;
    let parent = path.parent().unwrap();
    write_private(&path, &data, previous.as_deref())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn shared(value: &Value) -> bool {
    let Ok(own) = reference(value) else {
        return true;
    };
    let Some(parent) = own.parent() else {
        return true;
    };
    if let Ok(Some(raw)) = bounded(&own, 8192) {
        if reference_bytes(value).is_ok_and(|expected| raw != expected) {
            return true;
        }
    } else if fs::symlink_metadata(&own).is_ok() {
        return true;
    }
    let Ok(entries) = fs::read_dir(parent) else {
        return parent.exists();
    };
    for (index, item) in entries.enumerate() {
        if index >= MAX_REFERENCES {
            return true;
        }
        let Ok(item) = item else {
            return true;
        };
        if item.path() == own {
            continue;
        }
        let valid = (|| -> Result<bool> {
            let raw = bounded(&item.path(), 8192)?.context("Missing shared reference")?;
            let link: Value = serde_json::from_slice(&raw)?;
            anyhow::ensure!(
                text(&link, "schema")? == "lian.install-reference/v1",
                "Unknown shared reference"
            );
            let bin = root(Path::new(text(&link, "bin_dir")?))?;
            let Some((other, _)) = receipt(&bin)? else {
                return Ok(true);
            };
            anyhow::ensure!(
                text(&other, "id")? == text(&link, "id")? && roots(&other)?.1 == roots(value)?.1,
                "Shared reference owner changed"
            );
            Ok(true)
        })();
        if valid.unwrap_or(true) {
            return true;
        }
    }
    false
}

pub(crate) struct PreparedInstall {
    value: Value,
    projected: Value,
    work: Vec<(PathBuf, PathBuf, Option<Value>, Value)>,
}

fn put_entry(value: &mut Value, entry: Value) {
    let entries = value["files"].as_array_mut().unwrap();
    entries
        .retain(|old| old.get("root") != entry.get("root") || old.get("path") != entry.get("path"));
    entries.push(entry);
}

fn prepare(input: &Value) -> Result<PreparedInstall> {
    fields(input, &["schema", "origin", "bin_dir", "data_dir", "files"])?;
    anyhow::ensure!(
        text(input, "schema")? == "lian.install-input/v1"
            && matches!(text(input, "origin")?, "manual" | "source" | "release"),
        "Unknown installation input/origin"
    );
    let (bin, data) = roots(input)?;
    anyhow::ensure!(
        manager(&bin).is_none(),
        "Package-managed installations must use their manager"
    );
    let previous = receipt(&bin)?;
    let id = super::upgrade::sha256_hex(path_text(&bin)?.as_bytes());
    let value = previous.as_ref().map(|(value, _)| value.clone()).unwrap_or_else(|| json!({"schema":"lian.install/v1","id": &id[..16],"bin_dir":bin,"data_dir":data,"origin":input["origin"],"files":[],"dirs":[]}));
    anyhow::ensure!(
        roots(&value)? == (bin.clone(), data.clone()),
        "Repeat installation changed its data root"
    );
    anyhow::ensure!(
        matches!(text(&value, "origin")?, "release" | "source" | "manual"),
        "Package-managed installation receipt cannot be replaced"
    );
    check_reference(&value)?;
    let mut work = Vec::new();
    let entries = files(input)?;
    let destinations = entries
        .iter()
        .map(|entry| {
            fields(entry, &["root", "path", "source"])?;
            target(input, entry)
        })
        .collect::<Result<Vec<_>>>()?;
    let mut seen = destinations.clone();
    unique_paths(&mut seen)?;
    let mut parents = Vec::new();
    let mut projected = value.clone();
    let shared_data = shared(&value);
    for (entry, destination) in entries.iter().zip(destinations) {
        let source = absolute(Path::new(text(entry, "source")?))?;
        let (size, hash) = digest(&source)?;
        let old = own_entry(&value, entry).cloned();
        if destination.exists() {
            let actual = digest(&destination)?;
            if old.is_none() && actual == (size, hash.clone()) {
                continue;
            }
            anyhow::ensure!(
                old.as_ref()
                    .is_some_and(
                        |old| old.get("size").and_then(Value::as_u64) == Some(actual.0)
                            && old.get("sha256").and_then(Value::as_str) == Some(actual.1.as_str())
                    ),
                "Unowned or modified destination requires inspection: {}",
                destination.display()
            );
            // Do not replace identical owned inodes, especially a live daemon.
            if actual == (size, hash.clone()) {
                continue;
            }
        }
        anyhow::ensure!(
            !shared_data || text(entry, "root")? != "data",
            "Shared registered assets require retention; use their owning installation"
        );
        if matches!(text(entry, "path")?, "liand" | "liand.exe") && old.is_some() {
            anyhow::ensure!(
                owned_daemon(&value)?.is_none(),
                "Stop the verified owned daemon before reinstalling its binary"
            );
        }
        let entry = json!({"root":text(entry,"root")?,"path":text(entry,"path")?,"size":size,"sha256":hash});
        put_entry(&mut projected, entry.clone());
        parents.push(destination.parent().unwrap().to_owned());
        work.push((source, destination, old, entry));
    }
    track_dirs(&parents, &mut projected, &bin, &data)?;
    files(&projected)?;
    anyhow::ensure!(
        projected["dirs"]
            .as_array()
            .is_some_and(|dirs| dirs.len() <= MAX_FILES),
        "Directory inventory is too large"
    );
    anyhow::ensure!(
        serde_json::to_vec(&projected)?.len() as u64 <= LIMIT,
        "Installation receipt is too large"
    );
    Ok(PreparedInstall {
        value,
        projected,
        work,
    })
}

impl PreparedInstall {
    pub(crate) fn with_receipt(
        mut self,
        value: Value,
        replaced: &[(PathBuf, Value)],
    ) -> Result<Self> {
        check_current(&value)?;
        let bin = roots(&self.value)?.0;
        anyhow::ensure!(
            replaced.len() == 2,
            "Asset handoff requires the captured binary pair"
        );
        let mut paths = Vec::new();
        for (path, entry) in replaced {
            validate_hash(entry)?;
            anyhow::ensure!(
                (path == &bin.join(if cfg!(windows) { "lian.exe" } else { "lian" })
                    || path == &bin.join(if cfg!(windows) { "liand.exe" } else { "liand" }))
                    && files(&self.value)?
                        .iter()
                        .any(|old| old.get("root") == entry.get("root")
                            && old.get("path") == entry.get("path"))
                    && files(&value)?.iter().any(|installed| installed == entry)
                    && target(&value, entry)? == *path
                    && matches(path, entry),
                "Asset handoff differs from the captured owned replacement"
            );
            paths.push(path.clone());
            put_entry(&mut self.value, entry.clone());
        }
        unique_paths(&mut paths)?;
        anyhow::ensure!(
            roots(&self.value)? == roots(&value)?
                && self.value.get("id") == value.get("id")
                && self.value.get("files") == value.get("files"),
            "Installation ownership changed after asset preflight"
        );
        let (bin, data) = roots(&value)?;
        let mut projected = value.clone();
        let mut parents = Vec::new();
        for (_, path, _, entry) in &self.work {
            put_entry(&mut projected, entry.clone());
            parents.push(path.parent().unwrap().to_owned());
        }
        track_dirs(&parents, &mut projected, &bin, &data)?;
        files(&projected)?;
        anyhow::ensure!(
            serde_json::to_vec(&projected)?.len() as u64 <= LIMIT,
            "Prospective receipt exceeds its limit"
        );
        self.value = value;
        self.projected = projected;
        Ok(self)
    }

    pub(crate) fn apply(mut self) -> Result<Value> {
        upgrade_current(&self.value)?;
        let (bin, data) = roots(&self.value)?;
        let id = text(&self.value, "id")?.to_string();
        let new_data = !data.exists();
        mkdir(&bin, &mut self.value, &bin, &data)?;
        mkdir(&data, &mut self.value, &bin, &data)?;
        #[cfg(unix)]
        if new_data {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&data, fs::Permissions::from_mode(0o700))?;
        }
        #[cfg(not(unix))]
        let _ = new_data;
        save(&mut self.value)?;
        for (source, destination, old, entry) in self.work {
            upgrade_current(&self.value)?;
            anyhow::ensure!(
                text(&entry, "root")? != "data" || !shared(&self.value),
                "Another installation registered shared assets before copying"
            );
            if old.is_some() && matches!(text(&entry, "path")?, "liand" | "liand.exe") {
                anyhow::ensure!(
                    owned_daemon(&self.value)?.is_none(),
                    "Owned daemon started before binary replacement; stop it explicitly"
                );
            }
            mkdir(destination.parent().unwrap(), &mut self.value, &bin, &data)?;
            copy_checked(&source, &destination, old.as_ref(), &entry, &id)?;
            put_entry(&mut self.value, entry);
            // Keep earlier successful copies registered if a later file fails.
            save(&mut self.value)?;
        }
        register_reference(&self.value)?;
        Ok(self.value)
    }
}

pub(crate) fn install(manifest: &Path) -> Result<()> {
    let raw = bounded(&absolute(manifest)?, LIMIT)?.context("Missing installation manifest")?;
    let input: Value = serde_json::from_slice(&raw)?;
    let prepared = prepare(&input)?;
    let mut projected = prepared.projected.clone();
    profile(&mut projected, false)?;
    launcher(&mut projected, false, Some(&prepared))?;
    projected.as_object_mut().unwrap().remove("_read_hash");
    validate_effects(&projected)?;
    receipt_bytes(&projected)?;
    let mut value = prepared.apply()?;
    profile(&mut value, true)?;
    save(&mut value)?;
    launcher(&mut value, true, None)?;
    save(&mut value)?;
    println!(
        "{}",
        json!({"ok":true,"receipt":roots(&value)?.0.join(RECEIPT),"id":text(&value,"id")?,"files":files(&value)?.len(),"launcher":value.get("launcher").is_some()})
    );
    Ok(())
}

fn current() -> Result<(PathBuf, Value)> {
    let exe = fs::canonicalize(std::env::current_exe()?)?;
    let bin = root(exe.parent().context("Missing CLI directory")?)?;
    let (value, _) = receipt(&bin)?
        .context("No verified installation receipt; reinstall with a current installer")?;
    Ok((bin, value))
}

pub(crate) fn require_owned_destination(destination: &Path) -> Result<()> {
    let (bin, value) = current()?;
    anyhow::ensure!(
        manager(&bin).is_none()
            && matches!(text(&value, "origin")?, "manual" | "release" | "source"),
        "Use the installation's package manager"
    );
    inspect(destination)?;
    let destination = fs::canonicalize(destination)?;
    let entry = files(&value)?
        .iter()
        .find(|entry| target(&value, entry).ok().as_deref() == Some(destination.as_path()))
        .context("Upgrade destination is not installation-owned")?;
    anyhow::ensure!(
        matches(&destination, entry),
        "Modified upgrade destination requires inspection"
    );
    Ok(())
}

pub(crate) fn upgrade_current(value: &Value) -> Result<()> {
    check_current(value)?;
    anyhow::ensure!(
        manager(&roots(value)?.0).is_none()
            && matches!(text(value, "origin")?, "manual" | "release" | "source"),
        "Installation ownership changed; use its manager"
    );
    Ok(())
}

pub(crate) fn upgrade_scope(bin: &Path, data: &Path) -> Result<Value> {
    let bin = root(bin)?;
    anyhow::ensure!(
        manager(&bin).is_none(),
        "Package-managed upgrades must use their manager"
    );
    let (value, _) = receipt(&bin)?
        .context("No verified installation receipt; reinstall with the current installer")?;
    anyhow::ensure!(
        roots(&value)?.1 == root(data)?
            && matches!(text(&value, "origin")?, "manual" | "release" | "source"),
        "Upgrade selects a different or package-owned installation"
    );
    if shared(&value) {
        anyhow::ensure!(owned_daemon(&value)?.is_none() && value.get("service").is_none(), "Registered installations share this daemon/service; retain it and use its owning installation");
    }
    Ok(value)
}

fn backup_path(value: &Value, entry: &Value) -> Result<PathBuf> {
    let name = text(entry, "path")?;
    anyhow::ensure!(
        matches!(
            name,
            "lian.bak"
                | "liand.bak"
                | "lian.old.exe"
                | "liand.old.exe"
                | "lian.old"
                | "liand.old"
                | "lian.exe.old"
                | "liand.exe.old"
        ),
        "Unknown backup ownership path"
    );
    let path = roots(value)?.0.join(relative(name)?);
    inspect(&path)?;
    Ok(path)
}

pub(crate) fn record_backup(value: &mut Value, path: &Path, expected: &Value) -> Result<()> {
    upgrade_current(value)?;
    let bin = roots(value)?.0;
    anyhow::ensure!(
        files(value)?.iter().any(|entry| entry == expected)
            && matches!(
                text(expected, "path")?,
                "lian" | "liand" | "lian.exe" | "liand.exe"
            ),
        "Backup does not belong to a captured owned binary"
    );
    let entry = json!({"path":path_text(path.strip_prefix(&bin)?)?,"size":expected["size"],"sha256":expected["sha256"]});
    anyhow::ensure!(
        backup_path(value, &entry)? == path && matches(path, &entry),
        "Backup differs from its captured owned source"
    );
    let mut next = value.clone();
    let entries = next
        .as_object_mut()
        .unwrap()
        .entry("backups")
        .or_insert(json!([]))
        .as_array_mut()
        .context("Invalid backup inventory")?;
    entries.retain(|old| old.get("path") != entry.get("path"));
    entries.push(entry);
    anyhow::ensure!(entries.len() <= 8, "Too many recovery backups");
    save(&mut next)?;
    *value = next;
    Ok(())
}

pub(crate) fn cleanup_backups(value: &mut Value) -> Result<Vec<PathBuf>> {
    upgrade_current(value)?;
    let entries = value
        .get("backups")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let paths = entries
        .iter()
        .map(|entry| backup_path(value, entry))
        .collect::<Result<Vec<_>>>()?;
    let mut retained = Vec::new();
    let mut remaining = Vec::new();
    for (entry, path) in entries.into_iter().zip(paths) {
        upgrade_current(value)?;
        if fs::symlink_metadata(&path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            continue;
        }
        if !matches(&path, &entry) || fs::remove_file(&path).is_err() {
            retained.push(path);
            remaining.push(entry);
        }
    }
    let mut next = value.clone();
    next["backups"] = json!(remaining);
    save(&mut next)?;
    *value = next;
    Ok(retained)
}

pub(crate) fn owned_file(value: &Value, path: &Path) -> Result<Value> {
    inspect(path)?;
    let path = fs::canonicalize(path)?;
    let entry = files(value)?
        .iter()
        .find(|entry| target(value, entry).ok().as_deref() == Some(path.as_path()))
        .context("Replacement destination is not installation-owned")?;
    anyhow::ensure!(
        matches(&path, entry),
        "Replacement destination changed; inspect it before updating"
    );
    Ok(entry.clone())
}

pub(crate) fn source_entry(old: &Value, source: &Path) -> Result<Value> {
    let (size, hash) = digest(source)?;
    let mut entry = old.clone();
    entry["size"] = json!(size);
    entry["sha256"] = json!(hash);
    Ok(entry)
}

pub(crate) fn prepare_assets(archive: &Path, value: &Value) -> Result<PreparedInstall> {
    let (bin, data) = roots(value)?;
    let mut entries = Vec::new();
    let mut directories = 0usize;
    for (kind, name) in [
        ("bin", "spaces"),
        ("data", "plugins"),
        ("data", "web"),
        ("data", "desktop"),
        ("data", "tui"),
    ] {
        let source = archive.join(name);
        inspect(&source)?;
        if !source.is_dir() {
            continue;
        }
        let mut pending = vec![source.clone()];
        while let Some(directory) = pending.pop() {
            directories += 1;
            anyhow::ensure!(
                directories <= MAX_FILES,
                "Bundle directory inventory is too large"
            );
            for item in fs::read_dir(directory)? {
                let item = item?;
                let path = item.path();
                inspect(&path)?;
                if item.file_type()?.is_dir() {
                    pending.push(path);
                } else {
                    anyhow::ensure!(
                        item.file_type()?.is_file() && entries.len() < MAX_FILES,
                        "Invalid or oversized bundled file inventory"
                    );
                    let relative = path_text(path.strip_prefix(&source)?)?;
                    #[cfg(windows)]
                    let relative = relative.replace('\\', "/");
                    entries.push(json!({"root":kind,"path":format!("{name}/{relative}"),"source":path_text(&path)?}));
                }
            }
        }
    }
    let input = json!({"schema":"lian.install-input/v1","origin":"release","bin_dir":bin,"data_dir":data,"files":entries});
    anyhow::ensure!(
        serde_json::to_vec(&input)?.len() as u64 <= LIMIT,
        "Bundle installation input is too large"
    );
    prepare(&input)
}

pub(crate) fn refresh_replaced(value: &mut Value, updates: &[(PathBuf, Value)]) -> Result<()> {
    upgrade_current(value)?;
    let mut next = value.clone();
    let mut paths = Vec::new();
    for (path, entry) in updates {
        anyhow::ensure!(
            files(value)?
                .iter()
                .any(|old| old.get("root") == entry.get("root")
                    && old.get("path") == entry.get("path")),
            "Replacement was not previously owned"
        );
        validate_hash(entry)?;
        anyhow::ensure!(
            target(value, entry)? == *path && matches(path, entry),
            "Installed replacement differs from its verified source"
        );
        paths.push(path.clone());
        put_entry(&mut next, entry.clone());
    }
    unique_paths(&mut paths)?;
    save(&mut next)?;
    *value = next;
    Ok(())
}

pub(crate) fn restore_upgrade_snapshot(
    value: &mut Value,
    previous: &Value,
) -> Result<Vec<PathBuf>> {
    upgrade_current(value)?;
    let bin = roots(value)?.0;
    let mut normalized = value.clone();
    let mut prior = previous.clone();
    for name in if cfg!(windows) {
        ["lian.exe", "liand.exe"]
    } else {
        ["lian", "liand"]
    } {
        let entry = owned_file(previous, &bin.join(name))?;
        put_entry(&mut normalized, entry.clone());
        put_entry(&mut prior, entry);
    }
    for key in ["_read_hash", "daemon", "backups"] {
        normalized.as_object_mut().unwrap().remove(key);
        prior.as_object_mut().unwrap().remove(key);
    }
    anyhow::ensure!(
        normalized == prior,
        "Nonbinary ownership changed; retain captured recovery assets"
    );
    let mut next = previous.clone();
    next["_read_hash"] = value["_read_hash"].clone();
    let mut backups = previous
        .get("backups")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut retained = Vec::new();
    for entry in value
        .get("backups")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if backups.iter().any(|old| old == entry) {
            continue;
        }
        let path = backup_path(value, entry)?;
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
            Ok(_) => anyhow::ensure!(matches(&path, entry), "Recovery backup changed; retain it"),
        }
        backups.retain(|old| old.get("path") != entry.get("path"));
        backups.push(entry.clone());
        retained.push(path);
    }
    if previous.get("backups").is_some() || !backups.is_empty() {
        next["backups"] = json!(backups);
    }
    save(&mut next)?;
    *value = next;
    Ok(retained)
}

pub(crate) async fn stop_for_upgrade(value: &Value) -> Result<bool> {
    check_current(value)?;
    let running = owned_daemon(value)?.is_some();
    anyhow::ensure!(
        !shared(value) || (!running && value.get("service").is_none()),
        "Shared daemon/service prevents this upgrade"
    );
    stop(value, false).await?;
    Ok(running)
}

fn hook_marker(cli: &Path, data: &Path) -> Result<PathBuf> {
    let key = super::upgrade::sha256_hex(path_text(cli)?.as_bytes());
    Ok(data.join(format!(".lian-hook-owner-{}.json", &key[..16])))
}

fn valid_marker(value: &Value, cli: &Path, data: &Path) -> bool {
    value.as_object().is_some_and(|object| object.len() == 4)
        && value.get("schema").and_then(Value::as_str) == Some("lian.hook-owner/v1")
        && value.get("cli").and_then(Value::as_str) == cli.to_str()
        && value.get("data_dir").and_then(Value::as_str) == data.to_str()
        && matches!(
            value.get("mode").and_then(Value::as_str),
            Some("direct" | "plugin")
        )
}

fn marker_owned(value: &Value) -> Result<bool> {
    let Some(marker) = value.get("hook_marker") else {
        return Ok(false);
    };
    let path = effect_path(marker)?;
    let Some(raw) = bounded(&path, 8192)? else {
        return Ok(false);
    };
    let (bin, data) = roots(value)?;
    let cli = bin.join(if cfg!(windows) { "lian.exe" } else { "lian" });
    let expected = serde_json::to_vec(
        &json!({"schema":"lian.hook-owner/v1","cli":cli,"data_dir":data,"mode":text(value,"hook_mode")?}),
    )?;
    Ok(path == hook_marker(&cli, &data)?
        && raw == expected
        && marker.get("size").and_then(Value::as_u64) == Some(raw.len() as u64)
        && marker.get("sha256").and_then(Value::as_str)
            == Some(super::upgrade::sha256_hex(&raw).as_str()))
}

pub(crate) fn plugin_hooks_owned(data: &Path) -> bool {
    (|| -> Result<bool> {
        let cli = fs::canonicalize(std::env::current_exe()?)?;
        let data = root(data)?;
        let raw = bounded(&hook_marker(&cli, &data)?, 8192)?
            .context("No explicit plugin Hook ownership")?;
        let value: Value = serde_json::from_slice(&raw)?;
        Ok(valid_marker(&value, &cli, &data)
            && value.get("mode").and_then(Value::as_str) == Some("plugin"))
    })()
    .unwrap_or(false)
}

pub(crate) fn setup_data() -> Result<PathBuf> {
    let cli = fs::canonicalize(std::env::current_exe()?)?;
    let bin = root(cli.parent().context("Missing CLI root")?)?;
    let data = root(&lian_core::data_dir())?;
    if let Some((value, _)) = receipt(&bin)? {
        anyhow::ensure!(
            roots(&value)?.1 == data,
            "Hook setup selects a different installation data root"
        );
    }
    if let Some(raw) = bounded(&hook_marker(&cli, &data)?, 8192)? {
        let value: Value = serde_json::from_slice(&raw)?;
        anyhow::ensure!(
            valid_marker(&value, &cli, &data),
            "Hook ownership marker changed; leaving configuration unchanged"
        );
    }
    Ok(data)
}

pub(crate) fn record_hooks(path: &Path, hook_nodes: Value, plugin: Option<bool>) -> Result<()> {
    let cli = fs::canonicalize(std::env::current_exe()?)?;
    let data = setup_data()?;
    let marker = hook_marker(&cli, &data)?;
    let mode = if plugin == Some(true) {
        "plugin"
    } else {
        "direct"
    };
    let mut marker_entry = None;
    if plugin.is_some() {
        inspect(&data)?;
        fs::create_dir_all(&data)?;
        let previous = bounded(&marker, 8192)?;
        let bytes = serde_json::to_vec(
            &json!({"schema":"lian.hook-owner/v1","cli":cli,"data_dir":data,"mode":mode}),
        )?;
        write_private(&marker, &bytes, previous.as_deref())?;
        marker_entry = Some(
            json!({"path":path_text(&marker)?,"size":bytes.len(),"sha256":super::upgrade::sha256_hex(&bytes)}),
        );
    }
    let bin = root(cli.parent().context("Missing CLI root")?)?;
    if let Some((mut value, _)) = receipt(&bin)? {
        anyhow::ensure!(
            roots(&value)?.1 == data,
            "Hook setup selects a different installation data root"
        );
        let list = value
            .as_object_mut()
            .unwrap()
            .entry("hooks")
            .or_insert(json!([]))
            .as_array_mut()
            .context("Invalid Hook ownership inventory")?;
        list.retain(|item| item.get("path").and_then(Value::as_str) != path.to_str());
        list.push(json!({"path":path_text(path)?,"nodes":hook_nodes}));
        if plugin.is_some() {
            value["hook_mode"] = json!(mode);
            value["hook_marker"] = marker_entry.context("Missing newly recorded Hook marker")?;
        }
        save(&mut value)?;
    }
    Ok(())
}

pub(crate) fn service_scope(binary: &Path, data: &Path) -> Result<()> {
    let (bin, value) = current()?;
    anyhow::ensure!(
        roots(&value)?.1 == root(data)?,
        "Service selects another installation data root"
    );
    anyhow::ensure!(
        fs::canonicalize(binary)? == bin.join(if cfg!(windows) { "liand.exe" } else { "liand" }),
        "Service binary belongs to another installation"
    );
    require_owned_destination(binary)
}

pub(crate) fn record_service(path: &Path, binary: &Path, data: &Path) -> Result<()> {
    service_scope(binary, data)?;
    let (_, mut value) = current()?;
    let (size, hash) = digest(path)?;
    value["service"] =
        json!({"path":path_text(path)?,"binary":path_text(binary)?,"size":size,"sha256":hash});
    save(&mut value)
}

pub(crate) fn check_service(path: &Path) -> Result<()> {
    let (_, value) = current()?;
    check_service_at(&value, path)
}

pub(crate) fn check_service_at(value: &Value, path: &Path) -> Result<()> {
    if let Some(entry) = value.get("service") {
        anyhow::ensure!(
            entry.get("path").and_then(Value::as_str) == path.to_str(),
            "Service path belongs to another installation"
        );
    }
    if path.exists() {
        anyhow::ensure!(
            value
                .get("service")
                .is_some_and(|entry| matches(path, entry)),
            "Shared service belongs to another installation or was modified"
        );
    }
    #[cfg(target_os = "linux")]
    if let Some(parent) = path.parent() {
        let link = parent.join("default.target.wants/liand.service");
        if fs::symlink_metadata(&link).is_ok() {
            inspect(link.parent().unwrap())?;
            anyhow::ensure!(
                value.get("service").is_some(),
                "Unowned service enable link requires inspection"
            );
            let target = fs::read_link(&link)?;
            anyhow::ensure!(
                target == path
                    || target == Path::new("../liand.service")
                    || fs::canonicalize(&link).ok().as_deref() == Some(path),
                "Service enable link belongs to another installation"
            );
        }
    }
    inspect(path)
}

#[cfg(windows)]
pub(crate) fn record_windows_service(xml: &str, binary: &Path, data: &Path) -> Result<()> {
    anyhow::ensure!(
        xml.len() <= 64 * 1024,
        "Windows service ownership is too large"
    );
    service_scope(binary, data)?;
    let (_, mut value) = current()?;
    value["service"] = json!({"windows_xml":xml,"binary":path_text(binary)?});
    save(&mut value)
}

#[cfg(windows)]
pub(crate) fn check_windows_service(xml: &str) -> Result<()> {
    anyhow::ensure!(
        xml.len() <= 64 * 1024,
        "Windows service ownership is too large"
    );
    let (_, value) = current()?;
    check_windows_service_at(&value, xml)
}

#[cfg(windows)]
pub(crate) fn check_windows_service_at(value: &Value, xml: &str) -> Result<()> {
    anyhow::ensure!(
        xml.len() <= 64 * 1024
            && value
                .pointer("/service/windows_xml")
                .and_then(Value::as_str)
                == Some(xml),
        "Windows task belongs to another installation or was modified"
    );
    Ok(())
}

pub(crate) fn remember_daemon(binary: &Path) -> Result<()> {
    let Ok((_, mut value)) = current() else {
        return Ok(());
    };
    remember_scoped(&mut value, binary)
}

pub(crate) fn remember_scoped(value: &mut Value, binary: &Path) -> Result<()> {
    let (bin, data) = roots(value)?;
    let Some(raw) = bounded(&data.join("daemon.json"), 16 * 1024)? else {
        return Ok(());
    };
    let info: DaemonInfo = serde_json::from_slice(&raw)
        .map_err(|_| anyhow::anyhow!("Invalid local daemon metadata"))?;
    let Some((image, start)) = identity(info.pid)? else {
        return Ok(());
    };
    anyhow::ensure!(
        image == fs::canonicalize(binary)? && image.parent() == Some(bin.as_path()),
        "Restarted daemon belongs to another installation"
    );
    owned_file(value, binary)?;
    value["daemon"] = json!({"pid":info.pid,"start":start,"node_id":info.node_id});
    save(value)
}

pub(crate) fn identity(pid: u32) -> Result<Option<(PathBuf, u64)>> {
    super::process_guard::identity(pid)
}

fn owned_daemon(value: &Value) -> Result<Option<DaemonInfo>> {
    let (bin, data) = roots(value)?;
    let Some(raw) = bounded(&data.join("daemon.json"), 16 * 1024)? else {
        return Ok(None);
    };
    let info: DaemonInfo = serde_json::from_slice(&raw)
        .map_err(|_| anyhow::anyhow!("Invalid local daemon metadata"))?;
    let Some((image, start)) = identity(info.pid)? else {
        return Ok(None);
    };
    let binary = bin.join(if cfg!(windows) { "liand.exe" } else { "liand" });
    if image != fs::canonicalize(&binary)?
        && value
            .get("daemon")
            .and_then(|entry| entry.get("pid"))
            .and_then(Value::as_u64)
            != Some(info.pid as u64)
    {
        return Ok(None);
    }
    let expected = value.get("daemon").context(
        "Live daemon has no verified installation start identity; stop it explicitly first",
    )?;
    anyhow::ensure!(
        expected.get("pid").and_then(Value::as_u64) == Some(info.pid as u64)
            && expected.get("start").and_then(Value::as_u64) == Some(start)
            && expected.get("node_id").and_then(Value::as_str) == Some(info.node_id.as_str()),
        "Refusing unknown or recycled daemon identity"
    );
    anyhow::ensure!(
        image == fs::canonicalize(&binary)?,
        "Daemon executable belongs to another installation"
    );
    let entry = files(value)?
        .iter()
        .find(|entry| target(value, entry).ok().as_deref() == Some(binary.as_path()))
        .context("Daemon executable is not owned")?;
    anyhow::ensure!(matches(&binary, entry), "Daemon executable was modified");
    Ok(Some(info))
}

pub(crate) fn restart_scope(value: &Value) -> Result<()> {
    upgrade_current(value)?;
    let data = roots(value)?.1;
    if let Some(raw) = bounded(&data.join("daemon.json"), 16 * 1024)? {
        let info: DaemonInfo = serde_json::from_slice(&raw)
            .map_err(|_| anyhow::anyhow!("Invalid local daemon metadata"))?;
        anyhow::ensure!(
            identity(info.pid)?.is_none(),
            "A live daemon occupies the recorded data root; refusing an unverified restart"
        );
    }
    Ok(())
}

pub(crate) fn verified_daemon(value: &Value) -> Result<DaemonInfo> {
    upgrade_current(value)?;
    owned_daemon(value)?.context("No verified owned daemon is running")
}

async fn stop(value: &Value, remove_service: bool) -> Result<()> {
    if shared(value) {
        return Ok(());
    }
    let service = value.get("service").is_some();
    // A foreign manual daemon can share this data root with an inactive owned
    // unit. Removing that unit must never invoke generic endpoint discovery.
    let Some(info) = owned_daemon(value)? else {
        if service {
            super::service::verify_inactive_product_service()?;
            if remove_service {
                super::service::remove_inactive_product_service()?;
            } else {
                super::service::quiesce_product_service()?;
            }
        }
        return Ok(());
    };
    let url = info.base_url();
    anyhow::ensure!(
        super::is_loopback_url(&url),
        "Product uninstall cannot stop a remote daemon"
    );
    let current = owned_daemon(value)?.context("Daemon identity changed before shutdown")?;
    anyhow::ensure!(
        current.pid == info.pid && current.token == info.token && current.node_id == info.node_id,
        "Daemon changed before shutdown"
    );
    let binary = roots(value)?
        .0
        .join(if cfg!(windows) { "liand.exe" } else { "liand" });
    let captured = (
        fs::canonicalize(binary)?,
        value
            .pointer("/daemon/start")
            .and_then(Value::as_u64)
            .context("Missing owned daemon birth")?,
    );
    let mut exit = super::process_guard::ExitWatch::capture(info.pid, &captured)?;
    let available = service && super::service::quiesce_product_service()?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(2))
        .build()?;
    if let Some(current) = owned_daemon(value)? {
        anyhow::ensure!(
            current.pid == info.pid
                && current.token == info.token
                && current.node_id == info.node_id,
            "Daemon changed before HTTP shutdown"
        );
        client
            .post(format!("{url}/v1/system/shutdown"))
            .bearer_auth(&info.token)
            .send()
            .await?
            .error_for_status()?;
    }
    super::upgrade::wait_for_daemon_shutdown(
        &client,
        &url,
        &mut exit,
        Duration::from_secs(10),
        Duration::from_millis(100),
    )
    .await
    .context("Owned daemon did not prove exit; refusing removal")?;
    if service {
        super::service::finish_product_service(available, remove_service)?;
    }
    Ok(())
}

fn remove_hooks(value: &Value) -> Result<()> {
    let entries = value
        .get("hooks")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    anyhow::ensure!(entries.len() <= 8, "Invalid Hook ownership inventory");
    for entry in entries {
        let path = Path::new(text(entry, "path")?);
        inspect(path)?;
        let previous = super::read_setup_config(path)?;
        let Some(raw) = previous.as_deref() else {
            continue;
        };
        let nodes = entry.get("nodes").context("Missing owned Hook nodes")?;
        if let Some(events) = nodes.as_object() {
            let mut config: Value = serde_json::from_str(raw)?;
            let mut changed = false;
            for (event, owned) in events {
                if let Some(groups) = config
                    .pointer_mut(&format!("/hooks/{event}"))
                    .and_then(Value::as_array_mut)
                {
                    groups.retain_mut(|group| {
                        let Some(hooks) = group.get_mut("hooks").and_then(Value::as_array_mut)
                        else {
                            return true;
                        };
                        let count = hooks.len();
                        hooks.retain(|hook| hook != owned);
                        let removed = count != hooks.len();
                        let empty = hooks.is_empty();
                        changed |= removed;
                        !(removed
                            && empty
                            && group.as_object().is_some_and(|object| object.len() == 1))
                    });
                }
            }
            if changed {
                let next = serde_json::to_string_pretty(&config)?;
                super::write_setup_config(path, Some(raw), &next)?;
            }
        } else if let Some(args) = nodes.as_array() {
            let config = super::parse_codex_config(raw)?;
            if let Some(notify) = config.notify {
                if notify.get_ref().len() == args.len()
                    && notify
                        .get_ref()
                        .iter()
                        .zip(args)
                        .all(|(old, new)| Some(old.as_str()) == new.as_str())
                {
                    let span = notify.span();
                    let line_start = raw[..span.start].rfind('\n').map_or(0, |index| index + 1);
                    let prefix = &raw[line_start..span.start];
                    anyhow::ensure!(
                        prefix.trim() == "notify =",
                        "Owned notify key moved; refusing a broad config edit"
                    );
                    let mut next = raw.to_string();
                    next.replace_range(line_start..span.end, "");
                    super::write_setup_config(path, Some(raw), &next)?;
                }
            }
        }
    }
    if marker_owned(value)? {
        fs::remove_file(effect_path(&value["hook_marker"])?)?;
    }
    Ok(())
}

fn remove_profile(value: &Value) -> Result<()> {
    #[cfg(windows)]
    return windows::remove_environment(value);
    #[cfg(not(windows))]
    {
        if let Some(profile) = value.get("profile") {
            let path = Path::new(text(profile, "path")?);
            inspect(path)?;
            if let Some(previous) = super::read_setup_config(path)? {
                let block = text(profile, "block")?;
                if previous.matches(block).count() == 1 {
                    super::write_setup_config(
                        path,
                        Some(&previous),
                        &previous.replacen(block, "", 1),
                    )?;
                }
            }
        }
        Ok(())
    }
}

fn plan_item(plan: &mut Value, removable: bool, kind: &str, path: &Path, reason: &str) {
    plan[if removable { "removable" } else { "retained" }]
        .as_array_mut()
        .unwrap()
        .push(json!({"kind":kind,"path":path,"reason":reason}));
}

fn preview_effects(value: &Value, shared: bool, no_daemon: bool, plan: &mut Value) -> Result<()> {
    if let Some(entries) = value.get("backups").and_then(Value::as_array) {
        for entry in entries {
            let path = backup_path(value, entry)?;
            plan_item(
                plan,
                matches(&path, entry),
                "backup",
                &path,
                "remove only the unchanged recorded recovery file",
            );
        }
    }
    if let Some(profile) = value.get("profile") {
        let path = effect_path(profile)?;
        let raw = super::read_setup_config(&path)?;
        plan_item(
            plan,
            raw.is_some_and(|raw| raw.matches(text(profile, "block").unwrap_or("")).count() == 1),
            "profile",
            &path,
            "remove only the unchanged owned block",
        );
    }
    if let Some(launcher) = value.get("launcher") {
        fields(launcher, &["path", "size", "sha256"])?;
        let path = effect_path(launcher)?;
        plan_item(
            plan,
            matches(&path, launcher),
            "launcher",
            &path,
            "remove only the unchanged owned launcher",
        );
    }
    if let Some(entries) = value.get("hooks").and_then(Value::as_array) {
        for entry in entries {
            let path = effect_path(entry)?;
            if let Some(raw) = super::read_setup_config(&path)? {
                let nodes = &entry["nodes"];
                let matching = if let Some(args) = nodes.as_array() {
                    super::parse_codex_config(&raw)?
                        .notify
                        .is_some_and(|notify| {
                            notify.get_ref().len() == args.len()
                                && notify
                                    .get_ref()
                                    .iter()
                                    .zip(args)
                                    .all(|(old, new)| Some(old.as_str()) == new.as_str())
                        })
                } else {
                    let config: Value = serde_json::from_str(&raw)?;
                    nodes.as_object().is_some_and(|events| {
                        events.iter().any(|(event, owned)| {
                            config
                                .pointer(&format!("/hooks/{event}"))
                                .and_then(Value::as_array)
                                .is_some_and(|groups| {
                                    groups.iter().any(|group| {
                                        group
                                            .get("hooks")
                                            .and_then(Value::as_array)
                                            .is_some_and(|hooks| hooks.contains(owned))
                                    })
                                })
                        })
                    })
                };
                plan_item(
                    plan,
                    matching,
                    "hooks",
                    &path,
                    "remove only matching recorded nodes/argv; preserve later edits",
                );
            } else {
                plan_item(plan, false, "hooks", &path, "configuration is missing");
            }
        }
    }
    if let Some(marker) = value.get("hook_marker") {
        let path = effect_path(marker)?;
        plan_item(
            plan,
            marker_owned(value)?,
            "hook_marker",
            &path,
            "remove only exact recorded marker bytes/digest",
        );
    }
    if value.get("windows").is_some() {
        plan_item(
            plan,
            true,
            "environment",
            &roots(value)?.0,
            "remove only unchanged owned User entries",
        );
    }
    if let Some(service) = value.get("service") {
        if !shared {
            super::service::verify_product_service()?;
            if no_daemon {
                super::service::verify_inactive_product_service()?;
            }
        }
        let path = service
            .get("path")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .unwrap_or(roots(value)?.0);
        plan_item(
            plan,
            !shared,
            "service",
            &path,
            if shared {
                "shared registered data; service retained"
            } else {
                "verified owned unit/task only; no foreign endpoint shutdown"
            },
        );
    }
    let reference = reference(value)?;
    let unchanged = bounded(&reference, 8192)?
        .is_some_and(|raw| reference_bytes(value).is_ok_and(|expected| raw == expected));
    plan_item(
        plan,
        unchanged,
        "reference",
        &reference,
        "remove only the unchanged per-installation reference",
    );
    plan_item(
        plan,
        true,
        "receipt",
        &roots(value)?.0.join(RECEIPT),
        "remove only the unchanged installation receipt",
    );
    Ok(())
}

pub(crate) fn run(
    dry_run: bool,
    yes: bool,
    as_json: bool,
    selected_data: Option<&Path>,
    selected_url: Option<&str>,
) -> Result<()> {
    let cli = fs::canonicalize(std::env::current_exe()?)?;
    let bin = root(cli.parent().context("Missing CLI root")?)?;
    let mut plan = json!({"ok":true,"dry_run":dry_run,"removable":[],"retained":[],"blocked":[],"manager_deferred":null,"user_data_retained":true});
    let value = match receipt(&bin) {
        Ok(Some((value, _))) => Some(value),
        Ok(None) => {
            plan["blocked"]
                .as_array_mut()
                .unwrap()
                .push(json!("No verified installation receipt"));
            None
        }
        Err(error) => {
            plan["blocked"]
                .as_array_mut()
                .unwrap()
                .push(json!(error.to_string()));
            None
        }
    };
    let owner = manager(&bin).or_else(|| {
        value
            .as_ref()
            .and_then(|value| value.get("origin").and_then(Value::as_str))
            .filter(|owner| !matches!(*owner, "manual" | "release" | "source"))
            .map(str::to_string)
    });
    if let Some(owner) = owner {
        plan["manager_deferred"] = json!(owner);
    }
    if let Some(value) = &value {
        if let Some(selected) = selected_data {
            anyhow::ensure!(
                root(selected)? == roots(value)?.1,
                "Selected data-dir belongs to a different installation"
            );
        }
        if let Some(url) = selected_url {
            anyhow::ensure!(
                super::is_loopback_url(url),
                "Uninstall does not target remote installations"
            );
        }
        let shared = shared(value);
        let daemon = owned_daemon(value);
        let running = daemon.as_ref().ok().is_some_and(Option::is_some);
        for entry in files(value)? {
            let path = target(value, entry)?;
            let keep = shared
                && (entry.get("root").and_then(Value::as_str) == Some("data")
                    || (matches!(
                        entry.get("path").and_then(Value::as_str),
                        Some("liand" | "liand.exe")
                    ) && (value.get("service").is_some() || running)));
            if keep || !matches(&path, entry) {
                plan_item(
                    &mut plan,
                    false,
                    "file",
                    &path,
                    if keep {
                        "shared installation"
                    } else {
                        "missing, changed or unowned"
                    },
                );
            } else {
                plan_item(&mut plan, true, "file", &path, "verified owned file");
            }
        }
        match daemon {
            Ok(Some(_)) => plan["daemon_shutdown"] = json!(!shared),
            Ok(None) => plan["daemon_shutdown"] = json!(false),
            Err(error) => plan["blocked"]
                .as_array_mut()
                .unwrap()
                .push(json!(error.to_string())),
        }
        let no_daemon = !running;
        if let Err(error) = preview_effects(value, shared, no_daemon, &mut plan) {
            plan["blocked"]
                .as_array_mut()
                .unwrap()
                .push(json!(error.to_string()));
        }
    }
    if !dry_run && !yes {
        plan["blocked"].as_array_mut().unwrap().push(json!(
            "Actual uninstall requires --yes; inspect --dry-run --json first"
        ));
    }
    if serde_json::to_vec(&plan)?.len() as u64 > LIMIT * 4 {
        plan["removable"] = json!([]);
        plan["retained"] = json!([]);
        plan["blocked"] =
            json!(["Ownership plan exceeds its output limit; no mutation was attempted"]);
    }
    plan["ok"] =
        json!(plan["blocked"].as_array().unwrap().is_empty() && plan["manager_deferred"].is_null());
    if !dry_run && plan["ok"] == true {
        let value = value.as_ref().unwrap();
        let removal = (|| -> Result<()> {
            check_current(value)?;
            anyhow::ensure!(
                manager(&bin).is_none(),
                "Package ownership changed; use its manager"
            );
            std::env::set_var("LIAN_DATA_DIR", roots(value)?.1);
            super::run_async(Box::pin(stop(value, true)))?;
            check_current(value)?;
            remove_hooks(value)?;
            remove_profile(value)?;
            if let Some(launcher) = value.get("launcher") {
                let path = Path::new(text(launcher, "path")?);
                if matches(path, launcher) {
                    fs::remove_file(path)?;
                }
            }
            // The running CLI is last; Windows reports a locked executable instead of force-deleting it.
            let items = plan["removable"].as_array().unwrap().clone();
            for item in items
                .iter()
                .filter(|item| item.get("kind").and_then(Value::as_str) == Some("backup"))
            {
                check_current(value)?;
                let path = Path::new(text(item, "path")?);
                let entry = value["backups"]
                    .as_array()
                    .context("Missing backup ownership")?
                    .iter()
                    .find(|entry| backup_path(value, entry).ok().as_deref() == Some(path))
                    .context("Backup ownership changed")?;
                anyhow::ensure!(
                    matches(path, entry),
                    "Recovery backup changed before removal; preserved"
                );
                if let Err(error) = fs::remove_file(path) {
                    plan_item(
                        &mut plan,
                        false,
                        "backup",
                        path,
                        "locked recorded backup retained",
                    );
                    return Err(error)
                        .context("Recovery backup removal is pending; receipt retained");
                }
            }
            for item in items.iter().filter(|item| {
                item.get("kind").and_then(Value::as_str) == Some("file")
                    && item.get("path").and_then(Value::as_str) != cli.to_str()
            }) {
                let path = Path::new(text(item, "path")?);
                let entry = files(value)?
                    .iter()
                    .find(|entry| target(value, entry).ok().as_deref() == Some(path))
                    .context("Removal inventory changed")?;
                check_current(value)?;
                if shared(value)
                    && (entry.get("root").and_then(Value::as_str) == Some("data")
                        || (value.get("service").is_some()
                            && matches!(
                                entry.get("path").and_then(Value::as_str),
                                Some("liand" | "liand.exe")
                            )))
                {
                    plan_item(
                        &mut plan,
                        false,
                        "file",
                        path,
                        "another installation registered shared data during removal",
                    );
                    continue;
                }
                anyhow::ensure!(
                    matches(path, entry),
                    "Installed file changed before removal: {}",
                    path.display()
                );
                fs::remove_file(path)?;
            }
            let mut dirs = value["dirs"]
                .as_array()
                .context("Missing directory inventory")?
                .iter()
                .map(|entry| directory(value, entry))
                .collect::<Result<Vec<_>>>()?;
            dirs.sort_unstable();
            dirs.dedup();
            for directory in dirs.into_iter().rev() {
                let _ = fs::remove_dir(directory);
            }
            let reference = reference(value)?;
            if let Some(raw) = bounded(&reference, 8192)? {
                if raw == reference_bytes(value)? {
                    fs::remove_file(&reference)?;
                } else {
                    plan_item(
                        &mut plan,
                        false,
                        "reference",
                        &reference,
                        "reference changed; preserved",
                    );
                }
            }
            let _ = fs::remove_dir(reference.parent().unwrap());
            if plan["removable"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item.get("path").and_then(Value::as_str) == cli.to_str())
            {
                let entry = files(value)?
                    .iter()
                    .find(|entry| target(value, entry).ok().as_deref() == Some(cli.as_path()))
                    .context("CLI ownership is missing")?;
                anyhow::ensure!(matches(&cli, entry), "CLI changed before removal");
                #[cfg(windows)]
                {
                    plan["pending_removal"] = json!({"path":cli,"receipt":bin.join(RECEIPT),"reason":"running Windows CLI requires later verified cleanup"});
                    anyhow::bail!(
                        "Running Windows CLI removal is pending; installation receipt is retained"
                    );
                }
                #[cfg(not(windows))]
                fs::remove_file(&cli)?;
            }
            let current = receipt(&bin)?.context("Receipt disappeared during removal")?;
            anyhow::ensure!(current.0 == *value, "Receipt changed during removal");
            fs::remove_file(bin.join(RECEIPT))?;
            Ok(())
        })();
        if let Err(error) = removal {
            plan["ok"] = json!(false);
            plan["blocked"]
                .as_array_mut()
                .unwrap()
                .push(json!(error.to_string()));
        }
    }
    if as_json {
        println!("{}", serde_json::to_string(&plan)?);
    } else {
        println!("{}", serde_json::to_string_pretty(&plan)?);
    }
    if plan["ok"] != true {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use std::process::Command;
    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(source: *const u16, destination: *const u16, flags: u32) -> i32;
    }
    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(Some(0)).collect()
    }
    pub fn replace(source: &Path, destination: &Path) -> Result<()> {
        anyhow::ensure!(
            unsafe { MoveFileExW(wide(source).as_ptr(), wide(destination).as_ptr(), 9) } != 0,
            "Windows replacement failed: {}",
            std::io::Error::last_os_error()
        );
        Ok(())
    }
    fn quote(value: &str) -> String {
        format!("'{}'", value.replace('\'', "''"))
    }
    pub(super) fn shell_path(path: &Path) -> Result<String> {
        let canonical = root(path)?;
        let presentation = super::super::windows_shell::path(path_text(&canonical)?)?;
        if canonical.exists() {
            anyhow::ensure!(
                fs::canonicalize(&presentation)? == canonical,
                "Legacy Windows shell path changed native identity"
            );
        }
        Ok(presentation)
    }
    fn powershell(stage: &str, script: &str) -> Result<String> {
        // A byte writer also works without a console; changing Console.OutputEncoding
        // can fail in detached PowerShell 5.1 hosts. Never publish raw stderr/values.
        let command = format!(
            "$lianStage='stdout.utf8';try{{$ErrorActionPreference='Stop';\
             $w=[IO.StreamWriter]::new([Console]::OpenStandardOutput(),[Text.UTF8Encoding]::new($false));\
             $w.AutoFlush=$true;[Console]::SetOut($w);$lianStage={};{script}\
             }}catch{{$e=$_.Exception;for($i=0;$i -lt 3 -and $null -ne $e;$i++){{\
             [Console]::Error.WriteLine(('LIAN_LIFECYCLE stage='+$lianStage+' type='+$e.GetType().FullName+' hresult='+('{{0:X8}}' -f $e.HResult)));\
             $e=$e.InnerException}};exit 1}}", quote(stage)
        );
        // Windows PowerShell 5.1 cannot load PowerShell 7 modules. Launched through
        // an intermediate process (e.g. lian.exe started from pwsh), it inherits
        // PS7's PSModulePath and cmdlet autoloading fails (Set-Acl). Removing it
        // makes Windows PowerShell construct its default module path at startup.
        let output = Command::new("powershell.exe")
            .env_remove("PSModulePath")
            .args(["-NoProfile", "-NonInteractive", "-Command", &command])
            .output()
            .with_context(|| format!("Windows lifecycle [{stage}] could not start"))?;
        anyhow::ensure!(
            output.status.success(),
            "{}",
            super::super::windows_shell::failure(stage, output.status.code(), &output.stderr)
        );
        Ok(String::from_utf8(output.stdout)
            .context("Windows lifecycle returned non-UTF-8 output")?
            .trim_end()
            .to_string())
    }
    pub fn restrict(path: &Path) -> Result<()> {
        let path = shell_path(path)?;
        powershell("acl.restrict", &format!("$p={};$lianStage='acl.rule.create';$a=[Security.AccessControl.FileSecurity]::new();$a.SetAccessRuleProtection($true,$false);$r=[Security.AccessControl.FileSystemAccessRule]::new([Security.Principal.WindowsIdentity]::GetCurrent().User,'FullControl','Allow');$a.AddAccessRule($r);$lianStage='acl.apply';Set-Acl -LiteralPath $p -AclObject $a",quote(&path)))?;
        Ok(())
    }
    pub fn install_environment(value: &mut Value, write: bool) -> Result<()> {
        let (bin, data) = roots(value)?;
        let bin_entry = shell_path(&bin)?;
        let data_entry = shell_path(&data)?;
        let old: Value = serde_json::from_str(&powershell("environment.read", "$j=@{path=[Environment]::GetEnvironmentVariable('Path','User');data=[Environment]::GetEnvironmentVariable('LIAN_DATA_DIR','User')}|ConvertTo-Json -Compress;[Console]::Out.Write($j)")?)?;
        let path = old.get("path").and_then(Value::as_str).unwrap_or("");
        let added = !path
            .split(';')
            .any(|part| part.eq_ignore_ascii_case(&bin_entry));
        let old_owned = value
            .pointer("/windows/path_added")
            .and_then(Value::as_bool)
            == Some(true);
        let old_entry = value
            .pointer("/windows/path_entry")
            .and_then(Value::as_str)
            .unwrap_or(path_text(&bin)?)
            .to_string();
        let owned = added || (old_owned && old_entry == bin_entry);
        let previous = value
            .pointer("/windows/data_previous")
            .cloned()
            .unwrap_or_else(|| old.get("data").cloned().unwrap_or(Value::Null));
        if let Some(previous) = previous.as_str() {
            let path = Path::new(previous);
            anyhow::ensure!(
                path.is_absolute(),
                "Previous User data-dir is not an absolute path"
            );
            path_text(path)?;
        } else {
            anyhow::ensure!(previous.is_null(), "Invalid previous User data-dir");
        }
        // Record the exact externally written spelling, separately from canonical roots.
        value["windows"] = json!({"path_added":if write {owned} else {false},
            "path_entry":bin_entry,"data_previous":previous,"data_written":data_entry});
        receipt_bytes(value)?;
        if !write {
            return Ok(());
        }
        let remove_old = old_owned
            && old_entry != bin_entry
            && path.split(';').filter(|part| *part == old_entry).count() == 1;
        if added || remove_old {
            let mut entries: Vec<_> = path
                .split(';')
                .filter(|part| !remove_old || *part != old_entry)
                .collect();
            if path.is_empty() {
                entries.clear();
            }
            if added {
                entries.push(&bin_entry);
            }
            powershell("environment.path.write", &format!(
                "$p=[string][Environment]::GetEnvironmentVariable('Path','User');if($p -cne {}){{throw 'User PATH changed'}};[Environment]::SetEnvironmentVariable('Path',{},'User')",
                quote(path), quote(&entries.join(";"))))?;
        }
        let expected = old
            .get("data")
            .and_then(Value::as_str)
            .map(quote)
            .unwrap_or("$null".into());
        powershell("environment.data.write", &format!(
            "if([Environment]::GetEnvironmentVariable('LIAN_DATA_DIR','User') -cne {expected}){{throw 'User data-dir changed'}};[Environment]::SetEnvironmentVariable('LIAN_DATA_DIR',{},'User')", quote(&data_entry)))?;
        Ok(())
    }
    pub fn remove_environment(value: &Value) -> Result<()> {
        let (bin, data) = roots(value)?;
        // Older receipts wrote canonical paths; never remove both aliases.
        let bin_entry = value
            .pointer("/windows/path_entry")
            .and_then(Value::as_str)
            .unwrap_or(path_text(&bin)?);
        let data_entry = value
            .pointer("/windows/data_written")
            .and_then(Value::as_str)
            .unwrap_or(path_text(&data)?);
        if value
            .pointer("/windows/path_added")
            .and_then(Value::as_bool)
            == Some(true)
        {
            powershell("environment.path.remove", &format!("$p=[Environment]::GetEnvironmentVariable('Path','User');$e=@($p-split ';');if(@($e|Where-Object {{$_ -ceq {}}}).Count -eq 1){{[Environment]::SetEnvironmentVariable('Path',(@($e|Where-Object {{$_ -cne {}}})-join ';'),'User')}}",quote(bin_entry),quote(bin_entry)))?;
        }
        let previous = value
            .pointer("/windows/data_previous")
            .and_then(Value::as_str)
            .map(quote)
            .unwrap_or("$null".into());
        powershell("environment.data.restore", &format!("if([Environment]::GetEnvironmentVariable('LIAN_DATA_DIR','User') -ceq {}){{[Environment]::SetEnvironmentVariable('LIAN_DATA_DIR',{previous},'User')}}",quote(data_entry)))?;
        Ok(())
    }
    pub fn install_launcher(value: &mut Value, bin: &Path, write: bool) -> Result<()> {
        let home = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .context("Missing APPDATA")?;
        let path = home.join(format!(
            "Microsoft/Windows/Start Menu/Programs/Lian-{}.lnk",
            text(value, "id")?
        ));
        inspect(&path)?;
        if path.exists() {
            anyhow::ensure!(
                value
                    .get("launcher")
                    .is_some_and(|entry| matches(&path, entry)),
                "Changed Windows shortcut requires inspection"
            );
        }
        let shortcut = shell_path(&path)?;
        let executable = shell_path(&bin.join("lian.exe"))?;
        let working = shell_path(bin)?;
        let data = shell_path(&roots(value)?.1)?;
        // COM bytes are produced only by the real write; reserve the maximum
        // permitted size/hash spellings before either preview or mutation.
        let mut projected = value.clone();
        projected["launcher"] =
            json!({"path":path_text(&path)?,"size":256*1024*1024,"sha256":"0".repeat(64)});
        receipt_bytes(&projected)?;
        if !write {
            *value = projected;
            return Ok(());
        }
        fs::create_dir_all(path.parent().unwrap())?;
        powershell("launcher.write", &format!("$lianStage='launcher.com.create';$w=New-Object -ComObject WScript.Shell;$lianStage='launcher.shortcut.create';$s=$w.CreateShortcut({});$lianStage='launcher.target';$s.TargetPath={};$lianStage='launcher.arguments';$s.Arguments={};$lianStage='launcher.working.directory';$s.WorkingDirectory={};$lianStage='launcher.save';$s.Save()",quote(&shortcut),quote(&executable),quote(&format!("--data-dir \"{data}\" ui")),quote(&working)))?;
        let (size, hash) = digest(&path)?;
        value["launcher"] = json!({"path":path_text(&path)?,"size":size,"sha256":hash});
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owned_file_accepts_equivalent_path_spelling() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!(
                "lian-owned-spelling-{}-{unique}",
                std::process::id()
            ));
        let bin = root.join("bin");
        let data = root.join("data");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&data).unwrap();
        let file = bin.join("liand.exe");
        fs::write(&file, b"owned binary").unwrap();
        let (size, hash) = digest(&file).unwrap();
        let value = json!({
            "schema":"lian.install/v1",
            "id":"0123456789abcdef",
            "bin_dir":path_text(&bin).unwrap(),
            "data_dir":path_text(&data).unwrap(),
            "origin":"manual",
            "files":[{"root":"bin","path":"liand.exe","size":size,"sha256":hash}],
            "dirs":[]
        });
        let alias = bin.join(".").join("liand.exe");
        assert_eq!(owned_file(&value, &alias).unwrap()["path"], "liand.exe");
        assert!(owned_file(&value, &data.join("other.exe")).is_err());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn missing_root_keeps_canonical_identity_after_creation() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let parent = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lian-install-root-{}-{unique}", std::process::id()));
        fs::create_dir(&parent).unwrap();
        let path = parent.join("nested").join("bin");
        #[cfg(windows)]
        let path = {
            let value = path_text(&path).unwrap();
            PathBuf::from(if let Some(unc) = value.strip_prefix(r"\\?\UNC\") {
                format!(r"\\{unc}")
            } else {
                value.strip_prefix(r"\\?\").unwrap_or(value).to_string()
            })
        };
        let expected = fs::canonicalize(&parent)
            .unwrap()
            .join("nested")
            .join("bin");
        let before = root(&path).unwrap();
        assert_eq!(before, expected);
        assert!(!path.exists());
        fs::create_dir_all(&path).unwrap();
        assert_eq!(root(&path).unwrap(), before);
        fs::remove_dir(&path).unwrap();
        fs::remove_dir(parent.join("nested")).unwrap();
        fs::remove_dir(parent).unwrap();
    }
}
