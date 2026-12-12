use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime};

use anyhow::{anyhow, bail, ensure, Context, Result};
use dashmap::DashMap;
use lian_core::{
    collect_space_exec_commands, is_forbidden_shell_exec, is_valid_space_slug, now_ms,
    parse_and_validate_space_toml, spaces_dir, validate_space_manifest,
    ApproveSpacePermissionsRequest, ArtifactItem, ExecSpaceCommandRequest, ExecSpaceCommandResult,
    RemixLineage, SpaceExportBundle, SpaceManifest, SpaceRecord, TaskItem, WsServerFrame,
};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tracing::warn;

use crate::db::Db;
use crate::secrets::{harden_dir_permissions, write_secret_file};
use crate::state::AppState;

const PACKAGE_FILE_LIMIT: u64 = 1024 * 1024;
const OUTPUT_LIMIT: usize = 64 * 1024;

pub struct SpaceManager {
    pub spaces: DashMap<String, SpaceRecord>,
    pub approvals: DashMap<String, Vec<Vec<String>>>,
    pub builtin_dir: Option<PathBuf>,
    pub builtins: BTreeMap<String, SpaceRecord>,
    // Filesystem swaps, approvals and watcher reloads commit in the same order.
    mutation_gate: Mutex<()>,
    // Rebuilt only on Space changes, not sorted/cloned on every task upsert.
    extractors: RwLock<Vec<SpaceManifest>>,
}

impl SpaceManager {
    pub fn new(db: &Db) -> Result<Self> {
        private_dir(&spaces_dir())?;
        let builtin_dir = discover_builtin_dir();
        let approvals = DashMap::new();
        for (id, commands) in db.load_space_approvals()? {
            if is_valid_space_slug(&id) {
                approvals.insert(
                    id,
                    commands
                        .into_iter()
                        .filter(|c| !is_forbidden_shell_exec(c))
                        .collect(),
                );
            }
        }
        let mut manager = Self {
            spaces: DashMap::new(),
            approvals,
            builtin_dir,
            builtins: BTreeMap::new(),
            mutation_gate: Mutex::new(()),
            extractors: RwLock::new(Vec::new()),
        };
        if let Some(dir) = &manager.builtin_dir {
            for id in package_ids(dir)? {
                match manager.read_record(&dir.join(&id), &id, true) {
                    Ok(record) => {
                        manager.builtins.insert(id, record);
                    }
                    Err(error) => warn!("Skipping invalid built-in Space: {error}"),
                }
            }
        }
        for (id, record) in &manager.builtins {
            manager.spaces.insert(id.clone(), record.clone());
        }
        for id in package_ids(&spaces_dir())? {
            if let Err(error) = manager.reload_id(None, &id) {
                warn!("Skipping invalid user Space {id}: {error}");
            }
        }
        manager.rebuild_extractors();
        Ok(manager)
    }

    pub fn list(&self) -> Vec<SpaceRecord> {
        let mut out: Vec<_> = self.spaces.iter().map(|e| e.value().clone()).collect();
        out.sort_by(|a, b| {
            a.builtin
                .cmp(&b.builtin)
                .then_with(|| a.manifest.name.cmp(&b.manifest.name))
                .then_with(|| a.manifest.id.cmp(&b.manifest.id))
        });
        out
    }

    pub fn get(&self, id: &str) -> Option<SpaceRecord> {
        if !is_valid_space_slug(id) {
            return None;
        }
        self.spaces.get(id).map(|e| e.value().clone())
    }

    fn with_approvals(&self, mut record: SpaceRecord) -> SpaceRecord {
        let requested = collect_space_exec_commands(&record.manifest);
        let grants = self.approvals.get(&record.manifest.id);
        record.approved_exec = requested
            .iter()
            .filter(|c| {
                !is_forbidden_shell_exec(c) && grants.as_ref().is_some_and(|g| g.contains(c))
            })
            .cloned()
            .collect();
        record.pending_exec = requested
            .into_iter()
            .filter(|c| !record.approved_exec.contains(c))
            .collect();
        record.exec_approved = record.pending_exec.is_empty();
        record
    }

    fn read_record(&self, dir: &Path, id: &str, builtin: bool) -> Result<SpaceRecord> {
        ensure_slug(id)?;
        ensure_real_dir(dir)?;
        let raw = read_package_file(&dir.join("space.toml"))?;
        let (manifest, report) = parse_and_validate_space_toml(&raw, &[]);
        ensure!(report.valid, "{}", report.errors.join("; "));
        let manifest = manifest.context("Missing Space manifest")?;
        ensure!(manifest.id == id, "Space id must match its directory name");
        let lineage_path = dir.join(".remix.json");
        let lineage = if lineage_path.try_exists()? {
            Some(serde_json::from_str::<RemixLineage>(&read_package_file(
                &lineage_path,
            )?)?)
        } else {
            None
        };
        Ok(self.with_approvals(SpaceRecord {
            manifest,
            path: Some(dir.to_string_lossy().into_owned()),
            builtin,
            exec_approved: false,
            approved_exec: vec![],
            pending_exec: vec![],
            lineage,
            last_error: None,
            updated_at: now_ms(),
        }))
    }

    // Caller holds mutation_gate (except during single-threaded initialization).
    fn reload_id(&self, state: Option<&AppState>, id: &str) -> Result<Option<SpaceRecord>> {
        let result = self.reload_id_checked(state, id);
        if let Err(error) = &result {
            // Every failure, including a replaced directory/root symlink, suspends execution.
            if let Some(mut record) = self.get(id) {
                let message = error.to_string();
                if record.last_error.as_deref() != Some(&message) {
                    record.last_error = Some(message);
                    record.updated_at = now_ms();
                    self.publish(state, record);
                }
            }
        }
        result
    }

    fn reload_id_checked(&self, state: Option<&AppState>, id: &str) -> Result<Option<SpaceRecord>> {
        ensure_slug(id)?;
        let root = spaces_dir();
        let dir = root.join(id);
        let has_manifest = if root.try_exists()? {
            ensure_real_dir(&root)?;
            if dir.try_exists()? {
                ensure_real_dir(&dir)?;
            }
            dir.join("space.toml").try_exists()?
        } else {
            false
        };
        let next = if has_manifest {
            Some(self.read_record(&dir, id, false)?)
        } else {
            self.builtins
                .get(id)
                .cloned()
                .map(|r| self.with_approvals(r))
        };
        if let Some(mut record) = next {
            if let Some(previous) = self.get(id) {
                record.updated_at = previous.updated_at;
                if previous == record {
                    return Ok(Some(previous));
                }
            }
            record.updated_at = now_ms();
            self.publish(state, record.clone());
            Ok(Some(record))
        } else {
            if self.spaces.remove(id).is_some() {
                self.rebuild_extractors();
                if let Some(state) = state {
                    state.broadcast(WsServerFrame::SpaceRemoved { id: id.into() });
                }
            }
            Ok(None)
        }
    }

    fn publish(&self, state: Option<&AppState>, record: SpaceRecord) {
        self.spaces
            .insert(record.manifest.id.clone(), record.clone());
        self.rebuild_extractors();
        if let Some(state) = state {
            state.broadcast(WsServerFrame::SpaceUpdated { space: record });
        }
    }

    fn rebuild_extractors(&self) {
        *self.extractors.write().unwrap_or_else(|e| e.into_inner()) = self
            .list()
            .into_iter()
            .filter(|r| r.last_error.is_none() && !r.manifest.extractors.is_empty())
            .map(|r| r.manifest)
            .collect();
    }

    pub fn save_manifest(&self, state: &AppState, manifest: SpaceManifest) -> Result<SpaceRecord> {
        let report = validate_space_manifest(&manifest, &[]);
        ensure!(report.valid, "{}", report.errors.join("; "));
        let dir = user_space_path(&manifest.id)?;
        let raw = toml::to_string_pretty(&manifest)?;
        ensure!(
            raw.len() as u64 <= PACKAGE_FILE_LIMIT,
            "Space manifest exceeds 1 MB"
        );
        let _guard = self.mutation_gate.lock().unwrap_or_else(|e| e.into_inner());
        private_dir(&dir)?;
        write_secret_file(&dir.join("space.toml"), raw.as_bytes())?;
        self.reload_id(Some(state), &manifest.id)?
            .context("Space disappeared after save")
    }

    pub fn delete_space(&self, state: &AppState, id: &str) -> Result<bool> {
        let dir = user_space_path(id)?;
        let _guard = self.mutation_gate.lock().unwrap_or_else(|e| e.into_inner());
        if !dir.try_exists()? {
            return Ok(false);
        }
        ensure_real_dir(&dir)?;
        std::fs::remove_dir_all(&dir)?;
        state
            .db
            .lock()
            .map_err(|_| anyhow!("SQLite mutex poisoned"))?
            .delete_space_approval(id)?;
        self.approvals.remove(id);
        self.reload_id(Some(state), id)?;
        Ok(true)
    }

    pub fn approve_permissions(
        &self,
        state: &AppState,
        id: &str,
        req: ApproveSpacePermissionsRequest,
    ) -> Result<SpaceRecord> {
        ensure_slug(id)?;
        let _guard = self.mutation_gate.lock().unwrap_or_else(|e| e.into_inner());
        let mut record = self.get(id).context("Space not found")?;
        ensure!(
            record.last_error.is_none(),
            "Cannot approve an invalid Space"
        );
        let requested = collect_space_exec_commands(&record.manifest);
        let commands = if req.approve_all {
            requested.clone()
        } else {
            req.exec
        };
        if commands
            .iter()
            .any(|c| is_forbidden_shell_exec(c) || !requested.contains(c))
        {
            state.record_audit(
                "local",
                "space.approve",
                id,
                false,
                "Command is forbidden or not declared in permissions.exec",
            );
            bail!("Cannot approve commands outside the manifest exec allowlist");
        }
        for command in commands {
            if !record.approved_exec.contains(&command) {
                record.approved_exec.push(command);
            }
        }
        self.persist_approvals(state, id, &record.approved_exec)?;
        record = self.with_approvals(record);
        record.updated_at = now_ms();
        self.publish(Some(state), record.clone());
        Ok(record)
    }

    fn persist_approvals(&self, state: &AppState, id: &str, exec: &[Vec<String>]) -> Result<()> {
        ensure_slug(id)?;
        ensure!(
            exec.iter().all(|c| !is_forbidden_shell_exec(c)),
            "Forbidden shell command"
        );
        state
            .db
            .lock()
            .map_err(|_| anyhow!("SQLite mutex poisoned"))?
            .save_space_approval(id, exec, now_ms())?;
        self.approvals.insert(id.into(), exec.to_vec());
        state.record_audit(
            "local",
            "space.approve",
            id,
            true,
            &serde_json::to_string(exec)?,
        );
        Ok(())
    }

    pub async fn exec_command(
        &self,
        state: &AppState,
        id: &str,
        req: ExecSpaceCommandRequest,
    ) -> ExecSpaceCommandResult {
        let mut result = ExecSpaceCommandResult {
            ok: false,
            blocked: false,
            exit_code: None,
            stdout: String::new(),
            stderr: String::new(),
            error: None,
        };
        let record = self.get(id);
        if is_forbidden_shell_exec(&req.command)
            || record
                .as_ref()
                .is_none_or(|r| r.last_error.is_some() || !r.approved_exec.contains(&req.command))
        {
            result.blocked = true;
            result.error = Some("Permission denied: command is not approved in Space exec allowlist (or Space is missing/invalid)".into());
            state.record_audit(
                "local",
                "space.exec",
                id,
                false,
                result.error.as_deref().unwrap_or_default(),
            );
            return result;
        }
        // Recheck and spawn while serialized with permission/manifest changes. No lock spans await.
        let spawned = {
            let _guard = self.mutation_gate.lock().unwrap_or_else(|e| e.into_inner());
            // Do not execute a stale cached manifest between a disk edit and the next watcher tick.
            let reloaded = self.reload_id(Some(state), id);
            if reloaded.is_err()
                || self.get(id).is_none_or(|r| {
                    r.last_error.is_some() || !r.approved_exec.contains(&req.command)
                })
            {
                result.blocked = true;
                result.error = Some(
                    "Permission denied: command is not approved in Space exec allowlist".into(),
                );
                state.record_audit(
                    "local",
                    "space.exec",
                    id,
                    false,
                    "Allowlist changed before spawn",
                );
                return result;
            }
            let checked = (|| -> Result<_> {
                let record = self.get(id).context("Space not found")?;
                let cwd = exec_cwd(&record, req.cwd.as_deref())?;
                let program = resolve_exec_program(&req.command[0], &cwd)?;
                Ok((program, cwd))
            })();
            let (program, cwd) = match checked {
                Ok(checked) => checked,
                Err(error) => {
                    result.blocked = true;
                    result.error = Some(format!("Permission denied: {error}"));
                    state.record_audit(
                        "local",
                        "space.exec",
                        id,
                        false,
                        result.error.as_deref().unwrap_or_default(),
                    );
                    return result;
                }
            };
            let mut command = Command::new(program);
            command
                .args(&req.command[1..])
                .current_dir(cwd)
                .kill_on_drop(true);
            spawn_piped(&mut command)
        };
        state.record_audit(
            "local",
            "space.exec",
            id,
            true,
            &serde_json::to_string(&req.command).unwrap_or_default(),
        );
        match spawned {
            Ok(child) => match collect_output(child, Duration::from_secs(15)).await {
                Ok((status, stdout, stderr)) => {
                    result.ok = status.success();
                    result.exit_code = status.code();
                    result.stdout = stdout;
                    result.stderr = stderr;
                }
                Err(error) => result.error = Some(error.to_string()),
            },
            Err(error) => result.error = Some(error.to_string()),
        }
        result
    }

    pub fn export_space(&self, id: &str) -> Result<SpaceExportBundle> {
        ensure_slug(id)?;
        let record = self.get(id).context("Space not found")?;
        let readme = match &record.path {
            Some(path) => {
                if !record.builtin {
                    let _ = user_space_path(id)?;
                }
                ensure_real_dir(Path::new(path))?;
                optional_package_file(&Path::new(path).join("README.md"))?
            }
            None => None,
        };
        Ok(SpaceExportBundle {
            id: id.into(),
            toml: toml::to_string_pretty(&record.manifest)?,
            readme,
            lineage: record.lineage,
        })
    }

    /// Commit an already-validated isolated package, restoring both live files and grants on error.
    pub fn install_staged(
        &self,
        state: &AppState,
        id: &str,
        staging: &Path,
        exec: &[Vec<String>],
        replace: bool,
        expected_source: Option<(&SpaceRecord, Option<&str>)>,
    ) -> Result<SpaceRecord> {
        let target = user_space_path(id)?;
        let _guard = self.mutation_gate.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((expected, expected_readme)) = expected_source {
            let current = self
                .get(&expected.manifest.id)
                .context("Source Space removed during AI edit")?;
            ensure!(
                current == *expected,
                "Source Space or approvals changed during AI edit; retry with the new baseline"
            );
            let source_dir = Path::new(
                expected
                    .path
                    .as_deref()
                    .context("Source Space path missing")?,
            );
            let disk = self.read_record(source_dir, &expected.manifest.id, expected.builtin)?;
            ensure!(
                disk.manifest == expected.manifest && disk.lineage == expected.lineage,
                "Source Space changed on disk during AI edit; live edits were preserved"
            );
            ensure!(
                optional_package_file(&source_dir.join("README.md"))?.as_deref() == expected_readme,
                "Source Space README changed during AI edit; live edits were preserved"
            );
        }
        let staged = self.read_record(staging, id, false)?;
        let requested = collect_space_exec_commands(&staged.manifest);
        ensure!(
            exec.iter()
                .all(|c| !is_forbidden_shell_exec(c) && requested.contains(c)),
            "Invalid staged exec grants"
        );
        let exists = target.try_exists()?;
        ensure!(
            replace || (!exists && self.get(id).is_none()),
            "Target Space already exists"
        );
        if exists {
            ensure_real_dir(&target)?;
        }
        let backup = staging.with_file_name(format!("backup-{}", uuid::Uuid::new_v4().simple()));
        if exists {
            std::fs::rename(&target, &backup)?;
        }
        if let Err(error) = std::fs::rename(staging, &target) {
            if exists {
                std::fs::rename(&backup, &target).context("Failed to restore Space backup")?;
            }
            return Err(error.into());
        }
        if let Err(error) = self.persist_approvals(state, id, exec) {
            std::fs::rename(&target, staging).context("Failed to roll back staged Space")?;
            if exists {
                std::fs::rename(&backup, &target).context("Failed to restore Space backup")?;
            }
            return Err(error);
        }
        if exists {
            if let Err(error) = std::fs::remove_dir_all(&backup) {
                warn!("Failed to remove Space backup: {error}");
            }
        }
        // Use the validated in-memory manifest; do not introduce a fallible read after committing.
        let mut record = self.with_approvals(staged);
        record.path = Some(target.to_string_lossy().into_owned());
        record.updated_at = now_ms();
        self.publish(Some(state), record.clone());
        Ok(record)
    }

    pub fn apply_extractors(&self, task: &mut TaskItem) {
        let plans = self.extractors.read().unwrap_or_else(|e| e.into_inner());
        for space in plans.iter() {
            if !space.sources.iter().any(|source| {
                source.kind == "selector"
                    && (source.source_ids.is_empty()
                        || source
                            .source_ids
                            .iter()
                            .any(|s| s == "*" || task.source_id.starts_with(s)))
                    && (source.kinds.is_empty()
                        || source.kinds.iter().any(|k| k == "*" || k == &task.kind))
                    && source.tags.iter().all(|tag| task.matches_tag(tag))
            }) {
                continue;
            }
            if task.space_id.is_none() {
                task.space_id = Some(space.id.clone());
            }
            for (index, extractor) in space
                .extractors
                .iter()
                .enumerate()
                .filter(|(_, e)| e.on_status.contains(&task.status))
            {
                let id = format!("space:{}:{}:{index}", space.id, task.id);
                if task.artifacts.iter().any(|a| a.id == id) {
                    continue;
                }
                let render = |template: &str| {
                    template
                        .replace("{{task.title}}", &task.title)
                        .replace("{{task.summary}}", &task.summary)
                };
                task.artifacts.push(ArtifactItem {
                    id,
                    task_id: task.id.clone(),
                    space_id: Some(space.id.clone()),
                    kind: extractor.artifact_kind,
                    title: render(&extractor.title_template),
                    summary: extractor
                        .summary_template
                        .as_deref()
                        .map(render)
                        .unwrap_or_else(|| task.summary.clone()),
                    uri: None,
                    preview: None,
                    context_capsule_id: task.context_capsule_id.clone(),
                    actions: vec![],
                    archived: false,
                    created_at: task.updated_at,
                });
            }
        }
    }

    pub fn spawn_watcher(&self, state: Arc<AppState>) {
        let weak = Arc::downgrade(&state);
        let root = spaces_dir();
        // One small OS thread: all metadata/read calls stay off the async workers.
        if let Err(error) = std::thread::Builder::new()
            .name("liand-spaces".into())
            .spawn(move || {
                let mut watched = Vec::<WatchedSpace>::new();
                let mut root_stamp = None;
                loop {
                    let Some(state) = weak.upgrade() else {
                        break;
                    };
                    if *state
                        .db_flush_gate
                        .0
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                    {
                        break;
                    }
                    let stamp = fingerprint(&root);
                    if stamp != root_stamp {
                        match package_ids(&root) {
                            Ok(ids) => {
                                let _guard = state
                                    .spaces
                                    .mutation_gate
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner());
                                for old in &watched {
                                    if !ids.contains(&old.id) {
                                        let _ = state.spaces.reload_id(Some(&state), &old.id);
                                    }
                                }
                                watched = ids
                                    .into_iter()
                                    .map(|id| WatchedSpace::new(&root, id))
                                    .collect();
                                for entry in &watched {
                                    let _ = state.spaces.reload_id(Some(&state), &entry.id);
                                }
                                root_stamp = stamp;
                            }
                            Err(error) => warn!("Space watcher scan failed: {error}"),
                        }
                    } else {
                        for entry in &mut watched {
                            let next = entry.fingerprint();
                            if next != entry.stamp {
                                let _guard = state
                                    .spaces
                                    .mutation_gate
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner());
                                let _ = state.spaces.reload_id(Some(&state), &entry.id);
                                entry.stamp = next;
                            }
                        }
                    }
                    drop(state);
                    std::thread::sleep(Duration::from_millis(250));
                }
            })
        {
            warn!("Could not start Space watcher: {error}");
        }
    }
}

fn exec_cwd(record: &SpaceRecord, requested: Option<&str>) -> Result<PathBuf> {
    let Some(requested) = requested else {
        return Ok(std::env::current_dir()?.canonicalize()?);
    };
    let path = Path::new(requested);
    if path.is_absolute() {
        // An explicitly supplied project cwd is supported; package-relative paths cannot escape.
        ensure_real_dir(path)?;
        return Ok(path.canonicalize()?);
    }
    let root = Path::new(record.path.as_deref().context("Space path missing")?);
    ensure_real_dir(root)?;
    ensure!(
        !path
            .components()
            .any(|p| matches!(p, std::path::Component::ParentDir)),
        "Relative cwd cannot traverse outside its Space"
    );
    let root = root.canonicalize()?;
    let cwd = root.join(path).canonicalize()?;
    ensure!(cwd.starts_with(&root), "Relative cwd escapes its Space");
    ensure_real_dir(&cwd)?;
    Ok(cwd)
}

fn resolve_exec_program(program: &str, cwd: &Path) -> Result<PathBuf> {
    let path = Path::new(program);
    let has_path = path.is_absolute() || program.contains(['/', '\\']);
    let candidates = if has_path {
        vec![if path.is_absolute() {
            path.to_path_buf()
        } else {
            cwd.join(path)
        }]
    } else {
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .flat_map(|dir| {
                let dir = if dir.is_absolute() {
                    dir
                } else {
                    cwd.join(dir)
                };
                #[cfg(windows)]
                let candidates = vec![
                    dir.join(program),
                    dir.join(format!("{program}.exe")),
                    dir.join(format!("{program}.com")),
                    dir.join(format!("{program}.cmd")),
                    dir.join(format!("{program}.bat")),
                ];
                #[cfg(not(windows))]
                let candidates = vec![dir.join(program)];
                candidates
            })
            .collect()
    };
    for candidate in candidates {
        let Ok(metadata) = std::fs::metadata(&candidate) else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o111 == 0 {
                continue;
            }
        }
        let resolved = candidate.canonicalize()?;
        if has_path && !path.is_absolute() {
            ensure!(resolved.starts_with(cwd), "Relative executable escapes cwd");
        }
        ensure!(
            !is_forbidden_shell_exec(&[resolved.to_string_lossy().into_owned()]),
            "Resolved executable invokes a forbidden shell or dispatcher"
        );
        // A benign filename must not hide a shell script via its shebang.
        let mut prefix = [0u8; 256];
        let length = std::fs::File::open(&resolved)?.read(&mut prefix)?;
        if prefix[..length].starts_with(b"#!") {
            let line = String::from_utf8_lossy(&prefix[2..length]);
            let interpreter = line.split_whitespace().next().unwrap_or_default();
            ensure!(
                !is_forbidden_shell_exec(&[interpreter.into()]),
                "Executable script invokes a forbidden shell or dispatcher"
            );
        }
        return Ok(resolved);
    }
    bail!("Executable not found")
}

pub(crate) fn ensure_slug(id: &str) -> Result<()> {
    ensure!(is_valid_space_slug(id), "Invalid Space/capsule slug");
    Ok(())
}

pub(crate) fn user_space_path(id: &str) -> Result<PathBuf> {
    ensure_slug(id)?;
    let root = spaces_dir();
    ensure_real_dir(&root)?;
    Ok(root.join(id))
}

pub(crate) fn ensure_real_dir(path: &Path) -> Result<()> {
    // Checking only the leaf permits an ancestor (notably spaces/.staging) to redirect I/O.
    for ancestor in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        let metadata = std::fs::symlink_metadata(ancestor)?;
        ensure!(
            metadata.is_dir() && !metadata.file_type().is_symlink(),
            "Package directory and its ancestors must not be symlinks"
        );
    }
    Ok(())
}

pub(crate) fn private_dir(path: &Path) -> Result<()> {
    // Check/create each component in order, before any write beneath it. try_exists
    // follows dangling links, so it cannot be used to decide whether a directory is safe.
    let ancestors: Vec<_> = path
        .ancestors()
        .filter(|p| !p.as_os_str().is_empty())
        .collect();
    for ancestor in ancestors.into_iter().rev() {
        match std::fs::symlink_metadata(ancestor) {
            Ok(metadata) => ensure!(
                metadata.is_dir() && !metadata.file_type().is_symlink(),
                "Package directory and its ancestors must not be symlinks"
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let mut builder = std::fs::DirBuilder::new();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt;
                    builder.mode(0o700);
                }
                builder.create(ancestor)?;
            }
            Err(error) => return Err(error.into()),
        }
    }
    ensure_real_dir(path)?;
    harden_dir_permissions(path);
    Ok(())
}

pub(crate) fn read_package_file(path: &Path) -> Result<String> {
    ensure_real_dir(path.parent().context("Package file parent missing")?)?;
    let metadata = std::fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_file() && !metadata.file_type().is_symlink(),
        "Package file must be regular, not a symlink"
    );
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(path)?;
    ensure!(file.metadata()?.is_file(), "Package file must be regular");
    let mut raw = String::new();
    file.take(PACKAGE_FILE_LIMIT + 1).read_to_string(&mut raw)?;
    ensure!(
        raw.len() as u64 <= PACKAGE_FILE_LIMIT,
        "Package file exceeds 1 MB"
    );
    Ok(raw)
}

pub(crate) fn optional_package_file(path: &Path) -> Result<Option<String>> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => read_package_file(path).map(Some),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn package_ids(root: &Path) -> Result<Vec<String>> {
    if !root.try_exists()? {
        return Ok(vec![]);
    }
    ensure_real_dir(root)?;
    let mut ids = Vec::new();
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        if let Some(id) = entry
            .file_name()
            .to_str()
            .filter(|id| is_valid_space_slug(id))
        {
            ids.push(id.into());
        }
    }
    ids.sort();
    Ok(ids)
}

fn discover_builtin_dir() -> Option<PathBuf> {
    std::env::var_os("LIAN_BUILTIN_SPACES_DIR")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .or_else(|| {
            std::env::current_exe()
                .ok()?
                .parent()
                .map(|p| p.join("spaces"))
                .filter(|p| p.is_dir())
        })
        .or_else(|| {
            std::env::current_dir()
                .ok()
                .map(|p| p.join("spaces"))
                .filter(|p| p.is_dir())
        })
}

type Fingerprint = Option<(SystemTime, u64)>;
fn fingerprint(path: &Path) -> Fingerprint {
    let meta = std::fs::symlink_metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

struct WatchedSpace {
    id: String,
    dir: PathBuf,
    manifest: PathBuf,
    lineage: PathBuf,
    stamp: (Fingerprint, Fingerprint, Fingerprint),
}
impl WatchedSpace {
    fn new(root: &Path, id: String) -> Self {
        let dir = root.join(&id); // package_ids validated every id before path construction.
        let mut entry = Self {
            id,
            manifest: dir.join("space.toml"),
            lineage: dir.join(".remix.json"),
            dir,
            stamp: (None, None, None),
        };
        entry.stamp = entry.fingerprint();
        entry
    }
    fn fingerprint(&self) -> (Fingerprint, Fingerprint, Fingerprint) {
        (
            fingerprint(&self.dir),
            fingerprint(&self.manifest),
            fingerprint(&self.lineage),
        )
    }
}

fn spawn_piped(command: &mut Command) -> Result<tokio::process::Child> {
    Ok(command
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?)
}

pub(crate) async fn run_bounded(
    command: &mut Command,
    timeout: Duration,
) -> Result<(ExitStatus, String, String)> {
    collect_output(spawn_piped(command)?, timeout).await
}

async fn collect_output(
    mut child: tokio::process::Child,
    timeout: Duration,
) -> Result<(ExitStatus, String, String)> {
    let stdout = child.stdout.take().context("Missing stdout pipe")?;
    let stderr = child.stderr.take().context("Missing stderr pipe")?;
    let output = tokio::time::timeout(timeout, async {
        let (status, stdout, stderr) =
            tokio::join!(child.wait(), read_bounded(stdout), read_bounded(stderr));
        Ok::<_, anyhow::Error>((status?, stdout?, stderr?))
    })
    .await;
    match output {
        Ok(result) => result,
        Err(_) => {
            let _ = child.kill().await;
            bail!("Command timed out after {} seconds", timeout.as_secs());
        }
    }
}

async fn read_bounded(mut stream: impl AsyncRead + Unpin) -> Result<String> {
    let mut bytes = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let read = stream.read(&mut buf).await?;
        if read == 0 {
            break;
        }
        let keep = read.min(OUTPUT_LIMIT.saturating_sub(bytes.len()));
        bytes.extend_from_slice(&buf[..keep]); // Keep draining after the cap to prevent pipe deadlock.
    }
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    if text.len() > OUTPUT_LIMIT {
        let mut end = OUTPUT_LIMIT;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    Ok(text)
}
