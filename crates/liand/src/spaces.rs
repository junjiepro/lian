use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime};

use anyhow::{anyhow, bail, ensure, Context, Result};
use dashmap::DashMap;
use lian_core::{
    collect_space_exec_commands, is_forbidden_shell_exec, is_valid_space_slug, now_ms,
    parse_and_validate_space_toml, spaces_dir, validate_space_manifest,
    ApproveSpacePermissionsRequest, ArtifactItem, ArtifactKind, ExecSpaceCommandRequest,
    ExecSpaceCommandResult, RemixLineage, SpaceExportBundle, SpaceManifest, SpaceRecord,
    SpaceSource, TaskItem, TaskStatus, WsServerFrame,
};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::Notify;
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
    cli_sources: RwLock<BTreeMap<String, (String, SpaceSource)>>,
    cli_wake: Arc<Notify>,
    cli_run_now: dashmap::DashSet<String>,
    // Repeated identical executions must not churn the audit SQLite table either.
    exec_results: DashMap<String, ExecSpaceCommandResult>,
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
            cli_sources: RwLock::new(BTreeMap::new()),
            cli_wake: Arc::new(Notify::new()),
            cli_run_now: dashmap::DashSet::new(),
            exec_results: DashMap::new(),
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
        let records = self.list();
        let mut sources = BTreeMap::new();
        for record in records
            .iter()
            .filter(|r| r.last_error.is_none() && r.manifest.enabled)
        {
            for source in record.manifest.sources.iter().filter(|s| {
                s.kind == "cli"
                    && !s.command.is_empty()
                    && record.approved_exec.contains(&s.command)
            }) {
                let binding = source
                    .command
                    .iter()
                    .try_for_each(|arg| interpolate_space(arg, &record.manifest).map(|_| ()))
                    .and_then(|_| {
                        source
                            .cwd
                            .as_deref()
                            .map(|cwd| interpolate_space(cwd, &record.manifest))
                            .transpose()
                            .map(|_| ())
                    });
                if let Err(error) = binding {
                    warn!(space = %record.manifest.id, source = %source.id, "Skipping unbound Space command: {error}");
                    continue;
                }
                sources.insert(
                    format!("space-cli:{}:{}", record.manifest.id, source.id),
                    (record.manifest.id.clone(), source.clone()),
                );
            }
        }
        let mut plans = self.cli_sources.write().unwrap_or_else(|e| e.into_inner());
        if *plans != sources {
            *plans = sources;
            self.cli_wake.notify_one();
        }
        drop(plans);
        self.exec_results
            .retain(|key, _| sources_contains_execution(&self.cli_sources, key));
        *self.extractors.write().unwrap_or_else(|e| e.into_inner()) = records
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
        for source in record
            .manifest
            .sources
            .iter()
            .filter(|s| s.kind == "cli" && record.approved_exec.contains(&s.command))
        {
            self.cli_run_now
                .insert(format!("space-cli:{id}:{}", source.id));
        }
        self.cli_wake.notify_one();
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
        let collector = self
            .cli_sources
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .any(|(space_id, source)| {
                space_id == id && source.command == req.command && source.cwd == req.cwd
            });
        let result = self.exec_command_inner(state, id, &req).await;
        let key = serde_json::to_string(&(id, &req.command, &req.cwd)).unwrap_or_default();
        if !collector || self.exec_results.get(&key).is_none_or(|old| *old != result) {
            if collector {
                self.exec_results.insert(key, result.clone());
            }
            state.record_audit(
                "local",
                "space.exec",
                id,
                !result.blocked,
                &serde_json::to_string(&req.command).unwrap_or_default(),
            );
        }
        result
    }

    async fn exec_command_inner(
        &self,
        state: &AppState,
        id: &str,
        req: &ExecSpaceCommandRequest,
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
                return result;
            }
            let checked = (|| -> Result<_> {
                let record = self.get(id).context("Space not found")?;
                let argv = req
                    .command
                    .iter()
                    .map(|arg| interpolate_space(arg, &record.manifest))
                    .collect::<Result<Vec<_>>>()?;
                ensure!(
                    !is_forbidden_shell_exec(&argv),
                    "Interpolated command invokes a forbidden shell"
                );
                let requested_cwd = req
                    .cwd
                    .as_deref()
                    .map(|cwd| interpolate_space(cwd, &record.manifest))
                    .transpose()?;
                let cwd = exec_cwd(&record, requested_cwd.as_deref())?;
                let program = resolve_exec_program(&argv[0], &cwd)?;
                Ok((program, cwd, argv))
            })();
            let (program, cwd, argv) = match checked {
                Ok(checked) => checked,
                Err(error) => {
                    result.blocked = true;
                    result.error = Some(format!("Permission denied: {error}"));
                    return result;
                }
            };
            let mut command = Command::new(program);
            command.args(&argv[1..]).current_dir(cwd).kill_on_drop(true);
            spawn_piped(&mut command)
        };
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

    /// No periodic wakeup exists while the approved-source plan is empty.
    pub fn spawn_cli_collectors(&self, state: Arc<AppState>) {
        let weak = Arc::downgrade(&state);
        let wake = self.cli_wake.clone();
        tokio::spawn(async move {
            let mut scheduled =
                BTreeMap::<String, (String, SpaceSource, tokio::time::Instant)>::new();
            loop {
                let Some(state) = weak.upgrade() else { break };
                let notified = wake.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                let plans = state
                    .spaces
                    .cli_sources
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                scheduled.retain(|id, _| plans.contains_key(id));
                let now = tokio::time::Instant::now();
                for (id, (space_id, source)) in plans {
                    let force = state.spaces.cli_run_now.remove(&id).is_some();
                    let entry = scheduled
                        .entry(id)
                        .or_insert_with(|| (space_id.clone(), source.clone(), now));
                    if entry.1 != source || force {
                        *entry = (space_id, source, now);
                    }
                }
                let mut runs = Vec::new();
                for (id, (space_id, source, next)) in &mut scheduled {
                    if *next <= now {
                        *next = now + cli_interval(source);
                        let worker = state.clone();
                        let (id, space_id, source) = (id.clone(), space_id.clone(), source.clone());
                        runs.push(tokio::task::spawn_blocking(move || {
                            tokio::runtime::Handle::current().block_on(
                                worker
                                    .spaces
                                    .run_cli_source(&worker, &id, &space_id, &source),
                            );
                        }));
                    }
                }
                for result in futures_util::future::join_all(runs).await {
                    if let Err(error) = result {
                        warn!("Space CLI collector failed: {error}");
                    }
                }
                let deadline = scheduled.values().map(|(_, _, next)| *next).min();
                drop(state);
                tokio::select! {
                    _ = &mut notified => {},
                    _ = async {
                        if let Some(deadline) = deadline {
                            tokio::time::sleep_until(deadline).await;
                        } else {
                            std::future::pending::<()>().await;
                        }
                    } => {},
                }
            }
        });
    }

    async fn run_cli_source(
        &self,
        state: &AppState,
        id: &str,
        space_id: &str,
        source: &SpaceSource,
    ) {
        if !self
            .cli_sources
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .is_some_and(|plan| plan.0 == space_id && plan.1 == *source)
        {
            return;
        }
        let result = self
            .exec_command(
                state,
                space_id,
                ExecSpaceCommandRequest {
                    command: source.command.clone(),
                    cwd: source.cwd.clone(),
                },
            )
            .await;
        // A revoked/removed source must not resurrect a task after its in-flight run finishes.
        if !self
            .cli_sources
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .is_some_and(|plan| plan.0 == space_id && plan.1 == *source)
        {
            return;
        }
        let stdout = result.stdout.trim();
        let stderr = result.stderr.trim();
        let payload = serde_json::json!({
            "command": source.command, "exit_code": result.exit_code,
            "stdout": stdout, "stderr": stderr, "error": result.error,
        });
        let status = if result.ok {
            TaskStatus::Succeeded
        } else {
            TaskStatus::Failed
        };
        let title = format!(
            "{} — {}",
            self.get(space_id)
                .map(|r| r.manifest.name)
                .unwrap_or_else(|| space_id.into()),
            source.id
        );
        state.mutate_task(id, |current| {
            if current.as_ref().is_some_and(|t| t.payload == payload && t.status == status && t.title == title) {
                return None;
            }
            let now = now_ms();
            let summary = [stdout, stderr, result.error.as_deref().unwrap_or_default()]
                .into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n")
                .chars().take(1024).collect::<String>();
            let mut task = current.unwrap_or_else(|| TaskItem {
                id: id.into(), node_id: state.node.node_id.clone(), source_id: format!("space-cli:{space_id}"),
                parent_id: None, kind: "cli".into(), title: title.clone(), status,
                severity: status.default_severity(), progress: None, tags: vec![], badge: status.as_str().into(),
                summary: String::new(), metrics: vec![], payload: serde_json::Value::Null, raw: None,
                actions: vec![], started_at: Some(now), updated_at: now, ttl_ms: None,
                space_id: Some(space_id.into()), artifacts: vec![], decision: None, telemetry: None, context_capsule_id: None,
            });
            task.title = title;
            task.status = status;
            task.severity = status.default_severity();
            task.badge = status.as_str().into();
            task.summary = summary;
            task.payload = payload;
            task.updated_at = now;
            let artifact_id = format!("{id}:output");
            let old = task.artifacts.iter().find(|a| a.id == artifact_id).cloned();
            task.artifacts.retain(|a| a.id != artifact_id);
            if !stdout.is_empty() || !stderr.is_empty() {
                let text = if stdout.is_empty() { stderr } else { stdout };
                task.artifacts.push(ArtifactItem {
                    id: artifact_id, task_id: id.into(), space_id: Some(space_id.into()),
                    kind: ArtifactKind::MetricSnapshot, title: task.title.clone(), summary: task.summary.clone(),
                    uri: None, preview: Some(serde_json::json!({"text": text, "lines": text.lines().collect::<Vec<_>>(), "stderr": stderr})),
                    context_capsule_id: task.context_capsule_id.clone(), actions: vec![],
                    archived: old.as_ref().is_some_and(|a| a.archived), inferred: false,
                    created_at: old.map(|a| a.created_at).unwrap_or(now),
                });
            }
            Some(task)
        });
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
        cancelled: Option<&AtomicBool>,
    ) -> Result<SpaceRecord> {
        let target = user_space_path(id)?;
        let _guard = self.mutation_gate.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((expected, expected_readme)) = expected_source {
            let current = self
                .get(&expected.manifest.id)
                .context("Source Space removed during AI edit")?;
            ensure!(
                current.manifest == expected.manifest
                    && current.lineage == expected.lineage
                    && current.approved_exec == expected.approved_exec
                    && current.path == expected.path
                    && current.builtin == expected.builtin
                    && current.last_error == expected.last_error,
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
        ensure!(
            !cancelled.is_some_and(|flag| flag.load(Ordering::Acquire)),
            "AI Remix cancelled"
        );
        let rollback = if replace {
            if let Some(previous) = self.get(id) {
                let root = lian_core::data_dir().join("space-rollbacks");
                private_dir(&root)?;
                let revision = TemporaryPackage::new(&root)?;
                let readme = self.export_space(id)?.readme;
                write_revision(&revision.0, &previous, readme.as_deref())?;
                Some((DirectorySwap::new(&revision.0, &root.join(id))?, revision))
            } else {
                None
            }
        } else {
            None
        };
        ensure!(
            !cancelled.is_some_and(|flag| flag.load(Ordering::Acquire)),
            "AI Remix cancelled"
        );
        let swap = DirectorySwap::new(staging, &target)?;
        self.persist_approvals(state, id, exec)?;
        swap.commit();
        if let Some((rollback, _revision)) = rollback {
            rollback.commit();
        }
        // Use the validated in-memory manifest; do not introduce a fallible read after committing.
        let mut record = self.with_approvals(staged);
        record.path = Some(target.to_string_lossy().into_owned());
        record.updated_at = now_ms();
        self.publish(Some(state), record.clone());
        Ok(record)
    }

    pub fn rollback_space(&self, state: &AppState, id: &str) -> Result<Option<SpaceRecord>> {
        let target = user_space_path(id)?;
        let _guard = self.mutation_gate.lock().unwrap_or_else(|e| e.into_inner());
        let root = lian_core::data_dir().join("space-rollbacks");
        if !root.try_exists()? {
            return Ok(None);
        }
        ensure_real_dir(&root)?;
        let previous = root.join(id);
        if !previous.try_exists()? {
            return Ok(None);
        }
        let record = self.read_record(&previous, id, false)?;
        let exec: Vec<Vec<String>> =
            serde_json::from_str(&read_package_file(&previous.join(".rollback-exec.json"))?)?;
        let requested = collect_space_exec_commands(&record.manifest);
        ensure!(
            exec.iter()
                .all(|c| !is_forbidden_shell_exec(c) && requested.contains(c)),
            "Invalid rollback exec grants"
        );
        let stage = TemporaryPackage::new(&spaces_dir().join(".staging"))?;
        let readme = optional_package_file(&previous.join("README.md"))?;
        write_revision(&stage.0, &record, readme.as_deref())?;
        std::fs::remove_file(stage.0.join(".rollback-exec.json"))?;
        let swap = DirectorySwap::new(&stage.0, &target)?;
        self.persist_approvals(state, id, &exec)?;
        swap.commit();
        let mut restored = self.with_approvals(record);
        restored.path = Some(target.to_string_lossy().into_owned());
        restored.updated_at = now_ms();
        self.publish(Some(state), restored.clone());
        if let Err(error) = std::fs::remove_dir_all(&previous) {
            warn!("Could not clean rollback revision: {error}");
        }
        Ok(Some(restored))
    }

    pub fn apply_extractors(&self, task: &mut TaskItem) {
        // Clear legacy blank inferred cards rather than preserving manufactured evidence forever.
        task.artifacts.retain(|a| {
            !(a.inferred && a.id.starts_with("space:") && a.uri.is_none() && a.preview.is_none())
        });
        let plans = self.extractors.read().unwrap_or_else(|e| e.into_inner());
        for space in plans.iter() {
            let bound = task.space_id.as_deref() == Some(space.id.as_str());
            if task.space_id.is_some() && !bound {
                continue;
            }
            if !bound && (!space.enabled || !space_selector_matches(task, space)) {
                continue;
            }
            let Some((uri, preview)) = task_evidence(task) else {
                continue;
            };
            for (index, extractor) in space
                .extractors
                .iter()
                .enumerate()
                .filter(|(_, e)| e.on_status.contains(&task.status))
            {
                // A published proof already has the right renderer; don't wrap it in a duplicate.
                if task.artifacts.iter().any(|a| {
                    !a.inferred
                        && a.kind == extractor.artifact_kind
                        && a.space_id.as_deref().is_none_or(|id| id == space.id)
                }) {
                    continue;
                }
                let id = format!("space:{}:{}:{index}", space.id, task.id);
                let render = |template: &str| {
                    template
                        .replace("{{task.title}}", &task.title)
                        .replace("{{task.summary}}", &task.summary)
                };
                let artifact = ArtifactItem {
                    id: id.clone(),
                    task_id: task.id.clone(),
                    space_id: Some(space.id.clone()),
                    kind: extractor.artifact_kind,
                    title: render(&extractor.title_template),
                    summary: extractor
                        .summary_template
                        .as_deref()
                        .map(render)
                        .unwrap_or_else(|| task.summary.clone()),
                    uri: uri.clone(),
                    preview: Some(preview.clone()),
                    context_capsule_id: task.context_capsule_id.clone(),
                    actions: vec![],
                    archived: false,
                    inferred: true,
                    created_at: task.updated_at,
                };
                if let Some(existing) = task.artifacts.iter_mut().find(|a| a.id == id) {
                    let observed = existing
                        .preview
                        .as_ref()
                        .and_then(|p| p.get("observed_at"))
                        .and_then(serde_json::Value::as_i64)
                        .unwrap_or(existing.created_at);
                    if task.updated_at >= observed {
                        *existing = ArtifactItem {
                            archived: existing.archived,
                            created_at: existing.created_at,
                            actions: existing.actions.clone(),
                            ..artifact
                        };
                    }
                } else {
                    task.artifacts.push(artifact);
                }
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
                    // External edits are low frequency; API writes reload synchronously.
                    std::thread::sleep(Duration::from_secs(5));
                }
            })
        {
            warn!("Could not start Space watcher: {error}");
        }
    }
}

fn sources_contains_execution(
    plans: &RwLock<BTreeMap<String, (String, SpaceSource)>>,
    key: &str,
) -> bool {
    let Ok((id, command, cwd)) = serde_json::from_str::<(String, Vec<String>, Option<String>)>(key)
    else {
        return false;
    };
    plans
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .any(|(space_id, source)| *space_id == id && source.command == command && source.cwd == cwd)
}

fn space_selector_matches(task: &TaskItem, space: &SpaceManifest) -> bool {
    space.sources.iter().any(|source| {
        source.kind == "selector"
            && (source.source_ids.is_empty()
                || source.source_ids.iter().any(|id| {
                    id == "*"
                        || id == &task.source_id
                        || task.source_id.strip_prefix(id).is_some_and(|suffix| {
                            suffix.starts_with('.') || suffix.starts_with(':')
                        })
                }))
            && (source.kinds.is_empty() || source.kinds.iter().any(|k| k == "*" || k == &task.kind))
            && source
                .tags
                .iter()
                .all(|tag| tag == "*" || task.matches_tag(tag))
    })
}

fn nontrivial_text(value: &serde_json::Value) -> bool {
    value
        .as_str()
        .is_some_and(|text| text.trim().chars().count() >= 8)
}

fn concrete_preview(preview: &serde_json::Value) -> bool {
    ["path", "image_path", "uri"].iter().any(|key| {
        preview
            .get(key)
            .and_then(serde_json::Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
    }) || ["text", "diff"]
        .iter()
        .any(|key| preview.get(key).is_some_and(nontrivial_text))
        || preview
            .get("changed_files")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|a| !a.is_empty())
}

/// Only provider/command evidence, never a synthesized status or a previous inferred card.
fn task_evidence(task: &TaskItem) -> Option<(Option<String>, serde_json::Value)> {
    use serde_json::{json, Value};
    let mut preview = serde_json::Map::new();
    let mut uri = ["artifact_uri", "uri"].iter().find_map(|key| {
        task.payload
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
    });
    if let Some(value) = task.payload.get("preview").filter(|p| concrete_preview(p)) {
        if let Some(object) = value.as_object() {
            preview.extend(object.clone());
        }
    }
    for key in ["diff", "changed_files", "files_changed"] {
        if let Some(value) = task
            .payload
            .get(key)
            .filter(|v| nontrivial_text(v) || v.as_array().is_some_and(|a| !a.is_empty()))
        {
            preview.insert(
                if key == "files_changed" {
                    "changed_files"
                } else {
                    key
                }
                .into(),
                value.clone(),
            );
        }
    }
    if !task.metrics.is_empty() {
        preview.insert("metrics".into(), json!(task.metrics));
    }
    if let Some(output) = task
        .payload
        .get("verified_output")
        .filter(|v| nontrivial_text(v))
    {
        preview.insert("text".into(), output.clone());
    } else if task
        .payload
        .get("exit_code")
        .and_then(Value::as_i64)
        .is_some()
    {
        if let Some(output) = task.payload.get("stdout").filter(|v| nontrivial_text(v)) {
            preview.insert("text".into(), output.clone());
            preview.insert("exit_code".into(), task.payload["exit_code"].clone());
        }
    } else if task.kind == "cli" && task.status == TaskStatus::Succeeded {
        if let Some(output) = task
            .raw
            .as_deref()
            .filter(|s| s.trim().chars().count() >= 8)
        {
            preview.insert("text".into(), json!(output));
        }
    }
    if uri.is_none() && preview.is_empty() {
        if let Some(artifact) = task.artifacts.iter().find(|a| {
            !a.inferred
                && !a.archived
                && (a.uri.as_deref().is_some_and(|s| !s.trim().is_empty())
                    || a.preview.as_ref().is_some_and(concrete_preview))
        }) {
            uri = artifact.uri.clone();
            if let Some(object) = artifact.preview.as_ref().and_then(Value::as_object) {
                preview.extend(object.clone());
            }
        }
    }
    if uri.is_none() && preview.is_empty() {
        return None;
    }
    preview.insert("observed_at".into(), json!(task.updated_at));
    Some((uri, Value::Object(preview)))
}

fn space_field<'a>(root: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
    key.split('.')
        .try_fold(root, |value, segment| value.get(segment))
}

fn interpolate_space(input: &str, space: &SpaceManifest) -> Result<String> {
    let fields = serde_json::to_value(space)?;
    let mut output = String::new();
    let mut remaining = input;
    while let Some(start) = remaining.find("${") {
        output.push_str(&remaining[..start]);
        let rest = &remaining[start + 2..];
        let end = rest.find('}').context("Unclosed Space variable")?;
        let variable = &rest[..end];
        let key = variable
            .strip_prefix("space.")
            .context("Only ${space.*} variables are supported")?;
        let value = space.config.get(key).or_else(|| space_field(&fields, key).filter(|v| !v.is_null()))
            .or_else(|| fields.get("config").and_then(|config| space_field(config, key)))
            .with_context(|| format!("Unbound Space variable ${{{variable}}}; configure it before enabling this source"))?;
        let text = match value {
            serde_json::Value::String(text) => text.clone(),
            serde_json::Value::Number(_) | serde_json::Value::Bool(_) => value.to_string(),
            _ => bail!("Space variable ${{{variable}}} must have a scalar value"),
        };
        ensure!(
            !text.is_empty()
                && !text.contains("${")
                && !text.contains('\0')
                && text.len() <= 16 * 1024,
            "Space variable ${{{variable}}} is empty, recursive or invalid"
        );
        output.push_str(&text);
        remaining = &rest[end + 1..];
    }
    output.push_str(remaining);
    ensure!(
        output.len() <= 64 * 1024 && !output.contains('\0'),
        "Interpolated Space argument is too large or invalid"
    );
    Ok(output)
}

fn cli_interval(source: &SpaceSource) -> Duration {
    let millis = source
        .interval_secs
        .map(|s| s.saturating_mul(1000))
        .or(source.interval_ms)
        .unwrap_or(15_000)
        .clamp(5_000, 86_400_000);
    Duration::from_millis(millis)
}

pub(crate) struct TemporaryPackage(pub PathBuf);
impl TemporaryPackage {
    pub(crate) fn new(root: &Path) -> Result<Self> {
        private_dir(root)?;
        let path = root.join(format!(".package-{}", uuid::Uuid::new_v4().simple()));
        private_dir(&path)?;
        Ok(Self(path))
    }
}
impl Drop for TemporaryPackage {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_revision(dir: &Path, record: &SpaceRecord, readme: Option<&str>) -> Result<()> {
    write_secret_file(
        &dir.join("space.toml"),
        toml::to_string_pretty(&record.manifest)?.as_bytes(),
    )?;
    if let Some(readme) = readme {
        write_secret_file(&dir.join("README.md"), readme.as_bytes())?;
    }
    if let Some(lineage) = &record.lineage {
        write_secret_file(
            &dir.join(".remix.json"),
            &serde_json::to_vec_pretty(lineage)?,
        )?;
    }
    write_secret_file(
        &dir.join(".rollback-exec.json"),
        &serde_json::to_vec(&record.approved_exec)?,
    )?;
    Ok(())
}

/// Same-filesystem directory renames with automatic restoration until the database commit succeeds.
struct DirectorySwap {
    source: PathBuf,
    target: PathBuf,
    backup: Option<PathBuf>,
    committed: bool,
}
impl DirectorySwap {
    fn new(source: &Path, target: &Path) -> Result<Self> {
        ensure_real_dir(source)?;
        ensure_real_dir(target.parent().context("Swap target parent missing")?)?;
        let backup = if target.try_exists()? {
            ensure_real_dir(target)?;
            let backup =
                target.with_file_name(format!(".backup-{}", uuid::Uuid::new_v4().simple()));
            std::fs::rename(target, &backup)?;
            Some(backup)
        } else {
            None
        };
        if let Err(error) = std::fs::rename(source, target) {
            if let Some(backup) = &backup {
                std::fs::rename(backup, target).context("Failed to restore Space backup")?;
            }
            return Err(error.into());
        }
        Ok(Self {
            source: source.into(),
            target: target.into(),
            backup,
            committed: false,
        })
    }
    fn commit(mut self) {
        self.committed = true;
        if let Some(backup) = &self.backup {
            if let Err(error) = std::fs::remove_dir_all(backup) {
                warn!("Could not remove Space swap backup: {error}");
            }
        }
    }
}
impl Drop for DirectorySwap {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        let restore = (|| -> Result<()> {
            std::fs::rename(&self.target, &self.source)?;
            if let Some(backup) = &self.backup {
                std::fs::rename(backup, &self.target)?;
            }
            Ok(())
        })();
        if let Err(error) = restore {
            warn!("Could not restore Space swap: {error}");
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

fn is_macos_system_symlink(path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        matches!(path.to_str(), Some("/var" | "/tmp" | "/etc"))
            && std::fs::metadata(path).is_ok_and(|meta| meta.is_dir())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        false
    }
}

pub(crate) fn ensure_real_dir(path: &Path) -> Result<()> {
    // Checking only the leaf permits an ancestor (notably spaces/.staging) to redirect I/O.
    for ancestor in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        let metadata = std::fs::symlink_metadata(ancestor)?;
        ensure!(
            (metadata.is_dir() && !metadata.file_type().is_symlink())
                || is_macos_system_symlink(ancestor),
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
                (metadata.is_dir() && !metadata.file_type().is_symlink())
                    || is_macos_system_symlink(ancestor),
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
            let exe = std::env::current_exe().ok()?;
            let directory = exe.parent()?;
            let adjacent = directory.join("spaces");
            if adjacent.is_dir() {
                Some(adjacent)
            } else {
                directory
                    .parent()
                    .map(|prefix| prefix.join("share/lian/spaces"))
                    .filter(|p| p.is_dir())
            }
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

pub(crate) async fn run_bounded_cancellable(
    command: &mut Command,
    timeout: Duration,
    flag: &AtomicBool,
    kill: &Notify,
) -> Result<(ExitStatus, String, String)> {
    ensure!(!flag.load(Ordering::Acquire), "AI Remix cancelled");
    collect_output_inner(spawn_piped(command)?, timeout, Some((flag, kill))).await
}

async fn collect_output(
    child: tokio::process::Child,
    timeout: Duration,
) -> Result<(ExitStatus, String, String)> {
    collect_output_inner(child, timeout, None).await
}

pub(crate) async fn collect_output_inner(
    mut child: tokio::process::Child,
    timeout: Duration,
    cancellation: Option<(&AtomicBool, &Notify)>,
) -> Result<(ExitStatus, String, String)> {
    let stdout = child.stdout.take().context("Missing stdout pipe")?;
    let stderr = child.stderr.take().context("Missing stderr pipe")?;
    let output = tokio::select! {
        biased;
        _ = async {
            if let Some((flag, kill)) = cancellation {
                let notified = kill.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if !flag.load(Ordering::Acquire) { notified.await; }
            } else { std::future::pending::<()>().await; }
        } => {
            let _ = child.kill().await;
            bail!("AI Remix cancelled");
        },
        output = tokio::time::timeout(timeout, async {
            let (status, stdout, stderr) =
                tokio::join!(child.wait(), read_bounded(stdout), read_bounded(stderr));
            Ok::<_, anyhow::Error>((status?, stdout?, stderr?))
        }) => output,
    };
    match output {
        Ok(result) => result,
        Err(_) => {
            let _ = child.kill().await;
            bail!("Command timed out after {} seconds", timeout.as_secs());
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) static TEST_ENV: Mutex<()> = Mutex::new(());

    pub(crate) struct TestState {
        pub state: Arc<AppState>,
        root: PathBuf,
        old_data: Option<std::ffi::OsString>,
        old_builtins: Option<std::ffi::OsString>,
    }
    impl TestState {
        pub fn new() -> Self {
            let base = std::env::temp_dir()
                .canonicalize()
                .unwrap_or_else(|_| std::env::temp_dir());
            let root = base.join(format!("lian-space-test-{}", uuid::Uuid::new_v4()));
            private_dir(&root).unwrap();
            let old_data = std::env::var_os("LIAN_DATA_DIR");
            std::env::set_var("LIAN_DATA_DIR", &root);
            let old_builtins = std::env::var_os("LIAN_BUILTIN_SPACES_DIR");
            std::env::set_var(
                "LIAN_BUILTIN_SPACES_DIR",
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spaces"),
            );
            let state = AppState::init(
                Db::open(&root.join("test.db")).unwrap(),
                "127.0.0.1".into(),
                0,
            )
            .unwrap();
            Self {
                state,
                root,
                old_data,
                old_builtins,
            }
        }
    }
    impl Drop for TestState {
        fn drop(&mut self) {
            if let Some(old) = &self.old_data {
                std::env::set_var("LIAN_DATA_DIR", old);
            } else {
                std::env::remove_var("LIAN_DATA_DIR");
            }
            if let Some(old) = &self.old_builtins {
                std::env::set_var("LIAN_BUILTIN_SPACES_DIR", old);
            } else {
                std::env::remove_var("LIAN_BUILTIN_SPACES_DIR");
            }
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn audit_count(state: &AppState) -> i64 {
        let _guard = state.db.lock().unwrap();
        let connection = rusqlite::Connection::open(lian_core::data_dir().join("test.db")).unwrap();
        connection
            .query_row("SELECT COUNT(*) FROM audit_log", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn extractors_are_opt_in_evidence_backed_and_refresh_completed_turns() {
        let _env = TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let fixture = TestState::new();
        let spaces = &fixture.state.spaces;
        assert_eq!(spaces.builtins.len(), 8);
        let mut task: TaskItem = serde_json::from_value(serde_json::json!({
            "id": "turn", "node_id": "local", "source_id": "claude-code", "kind": "agent",
            "title": "Review", "status": "waiting_input", "severity": "attention", "badge": "turn done",
            "summary": "Finished turn", "updated_at": now_ms()
        })).unwrap();
        spaces.apply_extractors(&mut task);
        assert!(task.artifacts.is_empty());
        task.space_id = Some("pr-review-studio".into());
        spaces.apply_extractors(&mut task);
        assert!(task.artifacts.is_empty()); // A completion/Stop is not proof by itself.
        task.payload = serde_json::json!({"changed_files": ["src/main.rs"], "diff": "@@ -1 +1 @@\n-old\n+new"});
        task.space_id = None;
        spaces.apply_extractors(&mut task);
        assert!(task.artifacts.is_empty()); // Merely bundling eight packs does not activate them.
        let mut pack = spaces.get("pr-review-studio").unwrap().manifest;
        pack.enabled = true;
        spaces.save_manifest(&fixture.state, pack).unwrap();
        spaces.apply_extractors(&mut task);
        assert_eq!(task.artifacts.len(), 1);
        assert_eq!(
            task.artifacts[0].space_id.as_deref(),
            Some("pr-review-studio")
        );
        let created = task.artifacts[0].created_at;
        task.updated_at += 10;
        task.summary = "Updated verified diff".into();
        task.payload["diff"] = serde_json::json!("@@ -1 +1 @@\n-old\n+newer");
        spaces.apply_extractors(&mut task);
        assert_eq!(task.artifacts.len(), 1);
        assert_eq!(task.artifacts[0].summary, "Updated verified diff");
        assert_eq!(task.artifacts[0].created_at, created);
        assert!(task.artifacts[0].preview.as_ref().unwrap()["diff"]
            .as_str()
            .unwrap()
            .contains("newer"));
        task.artifacts.clear();
        task.source_id = "cli.git-status".into();
        task.kind = "cli".into();
        task.status = TaskStatus::Succeeded;
        spaces.apply_extractors(&mut task);
        assert_eq!(task.artifacts.len(), 1); // Correct git selector, not a bare `git` prefix mismatch.
    }

    #[tokio::test]
    async fn repo_path_and_config_interpolation_run_in_the_real_repository() {
        let _env = TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let fixture = TestState::new();
        let state = &fixture.state;
        let mut pack = state.spaces.get("multi-repo-git").unwrap().manifest;
        assert!(interpolate_space("${space.repo_path}", &pack)
            .unwrap_err()
            .to_string()
            .contains("Unbound"));
        pack.enabled = true;
        state.spaces.save_manifest(state, pack.clone()).unwrap();
        assert!(state.spaces.cli_sources.read().unwrap().is_empty());
        let repo = lian_core::data_dir().join("repository");
        private_dir(&repo).unwrap();
        assert!(std::process::Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success());
        std::fs::write(repo.join("proof.txt"), "Actual changed file").unwrap();
        pack.config.insert(
            "repo_path".into(),
            serde_json::json!(repo.to_string_lossy()),
        );
        pack.config.insert(
            "review".into(),
            serde_json::json!({"branch": "feature/real"}),
        );
        assert_eq!(
            interpolate_space("--branch=${space.review.branch}", &pack).unwrap(),
            "--branch=feature/real"
        );
        assert_eq!(
            interpolate_space("${space.id}", &pack).unwrap(),
            "multi-repo-git"
        );
        state.spaces.save_manifest(state, pack.clone()).unwrap();
        state
            .spaces
            .approve_permissions(
                state,
                &pack.id,
                ApproveSpacePermissionsRequest {
                    exec: vec![],
                    approve_all: true,
                },
            )
            .unwrap();
        let source = pack.sources.iter().find(|s| s.kind == "cli").unwrap();
        let result = state
            .spaces
            .exec_command(
                state,
                &pack.id,
                ExecSpaceCommandRequest {
                    command: source.command.clone(),
                    cwd: source.cwd.clone(),
                },
            )
            .await;
        assert!(result.ok, "{:?}", result);
        assert!(result.stdout.contains("proof.txt"));
        let id = "space-cli:multi-repo-git:git-status";
        state
            .spaces
            .run_cli_source(state, id, &pack.id, source)
            .await;
        let task = state.tasks.get(id).unwrap();
        assert!(task.artifacts.len() <= 2);
        assert!(task.artifacts.iter().all(|a| a.preview.is_some()));
        assert!(task
            .artifacts
            .iter()
            .any(|a| a.preview.as_ref().unwrap()["text"]
                .as_str()
                .is_some_and(|s| s.contains("proof.txt"))));
    }

    #[tokio::test]
    async fn approved_cli_scheduler_is_idle_safe_and_skips_unchanged_output() {
        let _env = TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let fixture = TestState::new();
        let state = &fixture.state;
        let mut manifest: SpaceManifest = toml::from_str(
            r#"
            schema = "lian.space/v1"
            id = "collector-smoke"
            name = "Collector smoke"
            tagline = "Actual command output"
            version = "1.0.0"
            [permissions]
            exec = [["git", "--version"]]
            [[sources]]
            id = "version"
            kind = "cli"
            command = ["git", "--version"]
            interval_secs = 60
        "#,
        )
        .unwrap();
        state.spaces.save_manifest(state, manifest.clone()).unwrap();
        state.spaces.spawn_cli_collectors(state.clone());
        let mut events = state.tx.subscribe();
        let before = audit_count(state);
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(state.tasks.is_empty());
        assert_eq!(before, audit_count(state));
        state
            .spaces
            .approve_permissions(
                state,
                "collector-smoke",
                ApproveSpacePermissionsRequest {
                    exec: vec![],
                    approve_all: true,
                },
            )
            .unwrap();
        let task = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let WsServerFrame::TaskUpsert { task } = events.recv().await.unwrap() {
                    if task.id == "space-cli:collector-smoke:version" {
                        break task;
                    }
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(task.status, TaskStatus::Succeeded);
        assert_eq!(task.space_id.as_deref(), Some("collector-smoke"));
        assert!(!task.artifacts[0].inferred);
        assert!(task.artifacts[0].preview.as_ref().unwrap()["text"]
            .as_str()
            .unwrap()
            .contains("git version"));
        state.flush_dirty_tasks();
        let before = audit_count(state);
        while events.try_recv().is_ok() {}
        state
            .spaces
            .run_cli_source(state, &task.id, "collector-smoke", &manifest.sources[0])
            .await;
        assert_eq!(
            state.tasks.get(&task.id).unwrap().updated_at,
            task.updated_at
        );
        assert!(!state.has_dirty_db_changes());
        assert!(matches!(
            events.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));
        assert_eq!(before, audit_count(state));
        manifest.sources[0].interval_secs = Some(0);
        assert_eq!(cli_interval(&manifest.sources[0]), Duration::from_secs(5));
    }

    #[cfg(unix)]
    #[test]
    fn real_dir_rejects_user_and_dangling_symlinks_but_allows_canonical_and_macos_temp() {
        use std::os::unix::fs::symlink;

        let base = std::env::temp_dir()
            .canonicalize()
            .unwrap_or_else(|_| std::env::temp_dir());
        let root = base.join(format!("lian-symlink-test-{}", uuid::Uuid::new_v4()));
        private_dir(&root).unwrap();

        let real_target = root.join("real");
        private_dir(&real_target).unwrap();
        assert!(ensure_real_dir(&real_target).is_ok());

        let link_dir = root.join("link-dir");
        symlink(&real_target, &link_dir).unwrap();
        assert!(ensure_real_dir(&link_dir).is_err());
        assert!(ensure_real_dir(&link_dir.join("nested")).is_err());
        assert!(private_dir(&link_dir.join("nested")).is_err());

        let dangling = root.join("dangling");
        symlink(root.join("missing-target"), &dangling).unwrap();
        assert!(ensure_real_dir(&dangling).is_err());
        assert!(private_dir(&dangling).is_err());
        assert!(private_dir(&dangling.join("child")).is_err());

        #[cfg(target_os = "macos")]
        {
            let mac_dir =
                std::env::temp_dir().join(format!("lian-macos-temp-test-{}", uuid::Uuid::new_v4()));
            private_dir(&mac_dir).unwrap();
            assert!(ensure_real_dir(&mac_dir).is_ok());
            let mac_link = mac_dir.join("nested-link");
            symlink(&real_target, &mac_link).unwrap();
            assert!(ensure_real_dir(&mac_link).is_err());
            assert!(private_dir(&mac_link.join("child")).is_err());
            let _ = std::fs::remove_dir_all(&mac_dir);
        }

        let _ = std::fs::remove_dir_all(&root);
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
