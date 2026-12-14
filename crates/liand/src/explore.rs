use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use lian_core::{
    collect_space_exec_commands, is_forbidden_shell_exec, is_valid_space_slug, now_ms,
    parse_and_validate_space_toml, AiRemixRequest, AiRemixResponse, AiRemixStage,
    ExploreSpaceEntry, RemixLineage, RemixPromptEntry, RemixSpaceRequest, SpaceRecord,
    SpaceValidationReport,
};
use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tokio::sync::Notify;

use crate::secrets::write_secret_file;
use crate::spaces::{
    ensure_real_dir, ensure_slug, optional_package_file, private_dir, read_package_file,
    run_bounded_cancellable, user_space_path, SpaceManager,
};
use crate::state::AppState;

#[derive(Default)]
struct RemoteCatalog {
    entries: Vec<ExploreSpaceEntry>,
    last_attempt: Option<Instant>,
}

pub struct ExploreManager {
    local: Vec<ExploreSpaceEntry>,
    remote_url: Option<String>,
    remote: Arc<Mutex<RemoteCatalog>>,
    jobs: Mutex<BTreeMap<String, Arc<RemixJob>>>,
}

#[derive(Default)]
struct RemixJob {
    cancelled: AtomicBool,
    finished: AtomicBool,
    // The subprocess owner selects this kill handle against bounded output collection.
    kill: Notify,
    // Linearize cancellation against the final filesystem/database commit.
    commit_gate: Mutex<()>,
}

struct ActiveJob<'a> {
    manager: &'a ExploreManager,
    id: String,
    job: Arc<RemixJob>,
}
impl Drop for ActiveJob<'_> {
    fn drop(&mut self) {
        self.job.finished.store(true, Ordering::Release);
        self.manager
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
    }
}

#[derive(Serialize, Deserialize)]
struct DraftMetadata {
    source_id: String,
    target_id: String,
    replace: bool,
    pending_exec: Vec<Vec<String>>,
    source: SpaceRecord,
    source_readme: Option<String>,
    package_digest: String,
}

impl ExploreManager {
    pub fn new(spaces: &SpaceManager) -> Self {
        let catalog = spaces.builtin_dir.as_ref().and_then(|dir| {
            read_package_file(&dir.join("index.json"))
                .ok()
                .and_then(|raw| serde_json::from_str::<Vec<ExploreSpaceEntry>>(&raw).ok())
        });
        let mut local = catalog.unwrap_or_else(|| {
            spaces
                .builtins
                .values()
                .map(|r| {
                    let m = &r.manifest;
                    let exec = collect_space_exec_commands(m);
                    ExploreSpaceEntry {
                        id: m.id.clone(),
                        name: m.name.clone(),
                        tagline: m.tagline.clone(),
                        category: m.category.clone(),
                        author: m.author.clone(),
                        repo: r
                            .lineage
                            .as_ref()
                            .and_then(|l| l.origin_repo.clone())
                            .unwrap_or_else(|| format!("builtin:{}", m.id)),
                        sha256: String::new(),
                        preview_image: None,
                        permissions_summary: if exec.is_empty() {
                            "Read-only".into()
                        } else {
                            "Exec approval required".into()
                        },
                        requires_exec: !exec.is_empty(),
                        tools: m.permissions.observe.clone(),
                        remix_count: 0,
                        tags: m.sources.iter().flat_map(|s| s.tags.clone()).collect(),
                        builtin: true,
                        installed: false,
                    }
                })
                .collect()
        });
        local.retain(|e| is_valid_space_slug(&e.id));
        for entry in &mut local {
            entry.builtin = true;
        }
        Self {
            local,
            remote_url: std::env::var("LIAN_EXPLORE_URL")
                .ok()
                .filter(|s| !s.trim().is_empty()),
            remote: Arc::new(Mutex::new(RemoteCatalog::default())),
            jobs: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn list_catalog(
        &self,
        state: &AppState,
        query: Option<&str>,
        category: Option<&str>,
    ) -> Vec<ExploreSpaceEntry> {
        self.refresh_remote(); // Fire-and-forget only when explicitly configured, at most once per 5m.
        let mut entries: BTreeMap<String, ExploreSpaceEntry> = self
            .remote
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entries
            .iter()
            .cloned()
            .map(|e| (e.id.clone(), e))
            .collect();
        for entry in &self.local {
            entries.insert(entry.id.clone(), entry.clone());
        }
        let query = query.unwrap_or_default().trim().to_lowercase();
        let category = category.unwrap_or_default().trim();
        let mut out: Vec<_> = entries
            .into_values()
            .map(|mut entry| {
                entry.installed = state.spaces.get(&entry.id).is_some();
                entry
            })
            .filter(|e| {
                (category.is_empty()
                    || category.eq_ignore_ascii_case("all")
                    || e.category.eq_ignore_ascii_case(category))
                    && (query.is_empty()
                        || [&e.id, &e.name, &e.tagline]
                            .into_iter()
                            .chain(e.tags.iter())
                            .chain(e.tools.iter())
                            .any(|s| s.to_lowercase().contains(&query)))
            })
            .collect();
        out.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
        out
    }

    fn refresh_remote(&self) {
        let Some(url) = &self.remote_url else {
            return;
        };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let mut cache = self.remote.lock().unwrap_or_else(|e| e.into_inner());
        if cache
            .last_attempt
            .is_some_and(|t| t.elapsed() < Duration::from_secs(300))
        {
            return;
        }
        cache.last_attempt = Some(Instant::now());
        drop(cache);
        let url = url.clone();
        let cache = self.remote.clone();
        runtime.spawn(async move {
            let fetched = async {
                let client = reqwest::Client::builder()
                    .timeout(Duration::from_secs(3))
                    .build()?;
                let mut response = client.get(url).send().await?.error_for_status()?;
                let mut bytes = Vec::new();
                while let Some(chunk) = response.chunk().await? {
                    ensure!(
                        bytes.len() + chunk.len() <= 1024 * 1024,
                        "Catalog exceeds 1 MB"
                    );
                    bytes.extend_from_slice(&chunk);
                }
                let mut entries: Vec<ExploreSpaceEntry> = serde_json::from_slice(&bytes)?;
                entries.retain(|e| is_valid_space_slug(&e.id));
                for e in &mut entries {
                    e.builtin = false;
                }
                Ok::<_, anyhow::Error>(entries)
            }
            .await;
            if let Ok(entries) = fetched {
                cache.lock().unwrap_or_else(|e| e.into_inner()).entries = entries;
            } // Offline/catalog errors leave the last successful cache usable.
        });
    }

    pub fn remix_space(&self, state: &AppState, req: RemixSpaceRequest) -> Result<SpaceRecord> {
        ensure_slug(&req.source_id)?;
        let source = state
            .spaces
            .get(&req.source_id)
            .context("Source Space not found")?;
        let slug = self.remix_slug(state, &req.source_id, req.new_slug.as_deref())?;
        let bundle = state.spaces.export_space(&req.source_id)?;
        let stage = StagingDir::new(&slug)?;
        let mut manifest = source.manifest;
        manifest.id = slug.clone();
        if let Some(name) = req.name {
            manifest.name = name;
        }
        manifest.remixed_from = Some(req.source_id.clone());
        let now = now_ms();
        let lineage = RemixLineage {
            origin_repo: source
                .lineage
                .as_ref()
                .and_then(|l| l.origin_repo.clone())
                .or_else(|| self.origin_repo(&req.source_id)),
            origin_sha: source.lineage.as_ref().and_then(|l| l.origin_sha.clone()),
            remixed_from: Some(req.source_id),
            agent: None,
            prompt_history: vec![],
            created_at: now,
            updated_at: now,
        };
        write_package(&stage.0, &manifest, bundle.readme.as_deref(), &lineage)?;
        let exec = if req.approve_permissions {
            manifest.permissions.exec.clone()
        } else {
            vec![]
        };
        state
            .spaces
            .install_staged(state, &slug, &stage.0, &exec, false, None, None)
    }

    fn remix_slug(&self, state: &AppState, source: &str, explicit: Option<&str>) -> Result<String> {
        if let Some(slug) = explicit {
            ensure_slug(slug)?;
            ensure!(
                state.spaces.get(slug).is_none() && !user_space_path(slug)?.try_exists()?,
                "Target Space already exists"
            );
            return Ok(slug.into());
        }
        // Reserve suffix space even when the source id already has the maximum length.
        let base = format!("{}-remix", &source[..source.len().min(46)]);
        for n in 1..=10_000 {
            let slug = if n == 1 {
                base.clone()
            } else {
                format!("{base}-{n}")
            };
            ensure_slug(&slug)?;
            if state.spaces.get(&slug).is_none() && !user_space_path(&slug)?.try_exists()? {
                return Ok(slug);
            }
        }
        bail!("Cannot find an unused remix slug")
    }

    fn origin_repo(&self, id: &str) -> Option<String> {
        self.local
            .iter()
            .find(|e| e.id == id)
            .map(|e| e.repo.clone())
    }

    pub fn cancel_ai_remix(&self, job_id: &str) -> bool {
        let job = self
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(job_id)
            .cloned();
        let Some(job) = job else { return false };
        let _guard = job.commit_gate.lock().unwrap_or_else(|e| e.into_inner());
        if job.finished.load(Ordering::Acquire) {
            return false;
        }
        job.cancelled.store(true, Ordering::Release);
        job.kill.notify_one();
        true
    }

    pub async fn ai_remix_space(
        &self,
        state: &AppState,
        source_id: &str,
        req: AiRemixRequest,
    ) -> Result<AiRemixResponse> {
        ensure_slug(source_id)?;
        let job_id = req
            .job_id
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        ensure!(
            !job_id.is_empty() && job_id.len() <= 128 && !job_id.chars().any(char::is_control),
            "Invalid AI Remix job id"
        );
        let job = Arc::new(RemixJob::default());
        {
            let mut jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
            ensure!(
                !jobs.contains_key(&job_id),
                "AI Remix job id is already active"
            );
            jobs.insert(job_id.clone(), job.clone());
        }
        let _active = ActiveJob {
            manager: self,
            id: job_id.clone(),
            job: job.clone(),
        };
        let mut response = empty_response(&job_id);
        if let Some(draft_id) = &req.commit_draft_id {
            ensure!(!req.preview_only, "A draft commit cannot also be a preview");
            if let Err(error) =
                self.commit_draft(state, source_id, draft_id, &req, &job, &mut response)
            {
                fail_stage(&mut response, "commit", error.to_string());
            }
        } else if let Err(error) = self
            .generate_remix(state, source_id, &req, &job, &mut response)
            .await
        {
            fail_stage(&mut response, "remix", error.to_string());
        }
        job.finished.store(true, Ordering::Release);
        Ok(response)
    }

    async fn generate_remix(
        &self,
        state: &AppState,
        source_id: &str,
        req: &AiRemixRequest,
        job: &RemixJob,
        response: &mut AiRemixResponse,
    ) -> Result<()> {
        let slug = req.new_slug.as_deref().unwrap_or(source_id);
        ensure_slug(slug)?;
        ensure!(
            !req.prompt.trim().is_empty() && req.prompt.len() <= 32 * 1024,
            "AI Remix prompt must be 1–32768 bytes"
        );
        let source = state
            .spaces
            .get(source_id)
            .context("Source Space not found")?;
        let replace = slug == source_id;
        ensure!(
            replace
                || (state.spaces.get(slug).is_none() && !user_space_path(slug)?.try_exists()?),
            "Target Space already exists"
        );
        let bundle = state.spaces.export_space(source_id)?;
        let original = source
            .path
            .as_ref()
            .map(|path| read_package_file(&Path::new(path).join("space.toml")))
            .transpose()?
            .unwrap_or_else(|| bundle.toml.clone());
        let draft_id = uuid::Uuid::new_v4().to_string();
        let mut stage = if req.preview_only {
            StagingDir::draft(&draft_id)?
        } else {
            StagingDir::new(slug)?
        };
        let mut initial = source.manifest.clone();
        initial.id = slug.into();
        if !replace {
            initial.remixed_from = Some(source_id.into());
        }
        write_secret_file(
            &stage.0.join("space.toml"),
            toml::to_string_pretty(&initial)?.as_bytes(),
        )?;
        if let Some(readme) = &bundle.readme {
            write_secret_file(&stage.0.join("README.md"), readme.as_bytes())?;
        }
        add_stage(response, "stage", "done", "Isolated package copied");
        let prompt = format!(
            "Edit only the isolated Lian Space at {}. Do not modify any live Space or other directory.\n\
             Schema lian.space/v1: schema,id,name,tagline,version (strings); category coding|ship|research|ops|personal; \
             attention.mode outcome_first|decisions_only|live_telemetry; permissions.observe/network string arrays, \
             git_read/notify booleans, exec argv arrays (no shells); sources selector(source_ids,tags,kinds) or cli(command must be in permissions.exec, interval_secs or interval_ms); \
             extractors on_status array, artifact_kind, title_template, summary_template with {{{{task.title}}}}/{{{{task.summary}}}}; \
             actions id,label,kind,command/target_agent/prompt/url; layout.preset artifact_gallery|decision_desk|bento|compare_branches.\n\
             Keep id exactly {slug:?}. No shell wrappers. README.md may be updated.\nUser request:\n{}",
            stage.0.join("space.toml").display(), req.prompt,
        );
        let (agent, mut command) = match agent_command(req.agent.as_deref(), &stage.0, &prompt) {
            Ok(chosen) => chosen,
            Err(error) => {
                fail_stage(response, "edit", error.to_string());
                return Ok(());
            }
        };
        command.current_dir(&stage.0).kill_on_drop(true);
        match run_bounded_cancellable(
            &mut command,
            Duration::from_secs(45),
            &job.cancelled,
            &job.kill,
        )
        .await
        {
            Ok((status, _, stderr)) if !status.success() => {
                fail_stage(
                    response,
                    "edit",
                    format!(
                        "Local agent failed ({status}): {}",
                        stderr.chars().take(1024).collect::<String>()
                    ),
                );
                return Ok(());
            }
            Err(error) => {
                fail_stage(response, "edit", error.to_string());
                return Ok(());
            }
            _ => add_stage(response, "edit", "done", &agent),
        }
        let raw = read_package_file(&stage.0.join("space.toml"))?;
        let manifest = validate_draft(&raw, slug, &source.approved_exec, response)?;
        response.pending_exec = response.validation.new_exec.clone();
        response.requires_permission_approval = !permissions_approved(req, &response.pending_exec);
        let now = now_ms();
        let mut lineage = source.lineage.clone().unwrap_or(RemixLineage {
            origin_repo: self.origin_repo(source_id),
            origin_sha: None,
            remixed_from: Some(source_id.into()),
            agent: None,
            prompt_history: vec![],
            created_at: now,
            updated_at: now,
        });
        if !replace {
            lineage.remixed_from = Some(source_id.into());
        }
        lineage.agent = Some(agent.clone());
        lineage.updated_at = now;
        lineage.prompt_history.push(RemixPromptEntry {
            prompt: req.prompt.clone(),
            agent: Some(agent),
            created_at: now,
        });
        let readme = optional_package_file(&stage.0.join("README.md"))?;
        // Reconstruct only validated data files, discarding agent-created extras and links.
        ensure_real_dir(&stage.0)?;
        std::fs::remove_dir_all(&stage.0)?;
        private_dir(&stage.0)?;
        write_package(&stage.0, &manifest, readme.as_deref(), &lineage)?;
        let _commit = job.commit_gate.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(!job.cancelled.load(Ordering::Acquire), "AI Remix cancelled");
        if req.preview_only {
            let metadata = DraftMetadata {
                source_id: source_id.into(),
                target_id: slug.into(),
                replace,
                pending_exec: response.pending_exec.clone(),
                source,
                source_readme: bundle.readme,
                package_digest: package_digest(&stage.0)?,
            };
            write_secret_file(
                &stage.0.join(".draft.json"),
                &serde_json::to_vec_pretty(&metadata)?,
            )?;
            response.draft_diff = Some(unified_diff(
                &original,
                &read_package_file(&stage.0.join("space.toml"))?,
            ));
            response.draft_id = Some(draft_id);
            response.ok = true;
            add_stage(
                response,
                "permissions",
                if response.requires_permission_approval {
                    "pending"
                } else {
                    "done"
                },
                "Draft only; live Space unchanged",
            );
            add_stage(
                response,
                "draft",
                "done",
                "Validated draft saved for review",
            );
            stage.1 = true;
        } else if response.requires_permission_approval {
            fail_stage(
                response,
                "permissions",
                "New exec commands require explicit approval; live Space unchanged".into(),
            );
        } else {
            add_stage(
                response,
                "permissions",
                "done",
                "No unapproved commands will go live",
            );
            let exec = approved_commands(req, response, &source.approved_exec);
            let record = state.spaces.install_staged(
                state,
                slug,
                &stage.0,
                &exec,
                replace,
                Some((&source, bundle.readme.as_deref())),
                Some(&job.cancelled),
            )?;
            response.rollback_available = replace;
            response.ok = true;
            response.space = Some(record);
            response.pending_exec.clear();
            add_stage(response, "swap", "done", "Live Space reloaded");
        }
        job.finished.store(true, Ordering::Release);
        Ok(())
    }

    fn commit_draft(
        &self,
        state: &AppState,
        source_id: &str,
        draft_id: &str,
        req: &AiRemixRequest,
        job: &RemixJob,
        response: &mut AiRemixResponse,
    ) -> Result<()> {
        ensure_slug(draft_id)?;
        let dir = lian_core::data_dir().join("space-drafts").join(draft_id);
        ensure_real_dir(&dir)?;
        let metadata: DraftMetadata =
            serde_json::from_str(&read_package_file(&dir.join(".draft.json"))?)?;
        ensure_slug(&metadata.target_id)?;
        ensure!(
            metadata.source_id == source_id
                && metadata.source.manifest.id == source_id
                && metadata.replace == (metadata.target_id == source_id),
            "Draft does not belong to this source Space"
        );
        ensure!(
            req.new_slug
                .as_ref()
                .is_none_or(|slug| *slug == metadata.target_id),
            "Draft target does not match requested slug"
        );
        ensure!(
            package_digest(&dir)? == metadata.package_digest,
            "Draft package changed after preview; request a new preview"
        );
        response.draft_id = Some(draft_id.into());
        let raw = read_package_file(&dir.join("space.toml"))?;
        validate_draft(
            &raw,
            &metadata.target_id,
            &metadata.source.approved_exec,
            response,
        )?;
        response.pending_exec = response.validation.new_exec.clone();
        ensure!(
            response.pending_exec == metadata.pending_exec,
            "Draft permission diff changed after preview"
        );
        response.requires_permission_approval = !permissions_approved(req, &response.pending_exec);
        if response.requires_permission_approval {
            fail_stage(
                response,
                "permissions",
                "New exec commands require explicit approval; draft preserved".into(),
            );
            return Ok(());
        }
        let stage = StagingDir::new(&metadata.target_id)?;
        // Copy exact validated bytes, never run an agent or reserialize reviewed TOML on commit.
        for name in ["space.toml", "README.md", ".remix.json"] {
            if let Some(raw) = optional_package_file(&dir.join(name))? {
                write_secret_file(&stage.0.join(name), raw.as_bytes())?;
            }
        }
        ensure!(
            package_digest(&stage.0)? == metadata.package_digest,
            "Draft changed during commit"
        );
        let exec = approved_commands(req, response, &metadata.source.approved_exec);
        let _commit = job.commit_gate.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(!job.cancelled.load(Ordering::Acquire), "AI Remix cancelled");
        let record = state.spaces.install_staged(
            state,
            &metadata.target_id,
            &stage.0,
            &exec,
            metadata.replace,
            Some((&metadata.source, metadata.source_readme.as_deref())),
            Some(&job.cancelled),
        )?;
        response.ok = true;
        response.space = Some(record);
        response.rollback_available = metadata.replace;
        response.pending_exec.clear();
        add_stage(
            response,
            "permissions",
            "done",
            "Reviewed exec commands approved",
        );
        add_stage(
            response,
            "swap",
            "done",
            "Exact reviewed draft installed; live Space reloaded",
        );
        if let Err(error) = std::fs::remove_dir_all(&dir) {
            response
                .validation
                .warnings
                .push(format!("Could not clean draft: {error}"));
        }
        job.finished.store(true, Ordering::Release);
        Ok(())
    }
}

struct StagingDir(PathBuf, bool);
impl StagingDir {
    fn new(slug: &str) -> Result<Self> {
        ensure_slug(slug)?;
        let spaces = lian_core::spaces_dir();
        private_dir(&spaces)?;
        let root = spaces.join(".staging");
        private_dir(&root)?;
        let path = root.join(format!(
            "{slug}-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..12]
        ));
        std::fs::create_dir(&path)?;
        crate::secrets::harden_dir_permissions(&path);
        Ok(Self(path, false))
    }
    fn draft(id: &str) -> Result<Self> {
        ensure_slug(id)?;
        let root = lian_core::data_dir().join("space-drafts");
        private_dir(&root)?;
        let path = root.join(id);
        std::fs::create_dir(&path)?;
        crate::secrets::harden_dir_permissions(&path);
        Ok(Self(path, false))
    }
}
impl Drop for StagingDir {
    fn drop(&mut self) {
        if !self.1 {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

fn write_package(
    dir: &Path,
    manifest: &lian_core::SpaceManifest,
    readme: Option<&str>,
    lineage: &RemixLineage,
) -> Result<()> {
    write_secret_file(
        &dir.join("space.toml"),
        toml::to_string_pretty(manifest)?.as_bytes(),
    )?;
    if let Some(readme) = readme {
        write_secret_file(&dir.join("README.md"), readme.as_bytes())?;
    }
    write_secret_file(
        &dir.join(".remix.json"),
        &serde_json::to_vec_pretty(lineage)?,
    )?;
    Ok(())
}

fn add_stage(response: &mut AiRemixResponse, step: &str, status: &str, detail: &str) {
    response.stages.push(AiRemixStage {
        step: step.into(),
        status: status.into(),
        detail: Some(detail.into()),
    });
}
fn fail_stage(response: &mut AiRemixResponse, step: &str, error: String) {
    add_stage(response, step, "failed", &error);
    response.error = Some(error);
}

fn empty_response(job_id: &str) -> AiRemixResponse {
    AiRemixResponse {
        ok: false,
        space: None,
        stages: vec![],
        validation: SpaceValidationReport {
            valid: false,
            errors: vec![],
            warnings: vec![],
            requested_exec: vec![],
            new_exec: vec![],
        },
        requires_permission_approval: false,
        pending_exec: vec![],
        error: None,
        draft_id: None,
        draft_diff: None,
        job_id: Some(job_id.into()),
        rollback_available: false,
    }
}

fn permissions_approved(req: &AiRemixRequest, pending: &[Vec<String>]) -> bool {
    pending.is_empty()
        || (req.approve_new_permissions
            && req
                .approved_exec
                .as_ref()
                .is_none_or(|approved| pending.iter().all(|c| approved.contains(c))))
}

fn approved_commands(
    req: &AiRemixRequest,
    response: &AiRemixResponse,
    baseline: &[Vec<String>],
) -> Vec<Vec<String>> {
    response
        .validation
        .requested_exec
        .iter()
        .filter(|c| {
            baseline.contains(c)
                || (req.approve_new_permissions
                    && req
                        .approved_exec
                        .as_ref()
                        .is_none_or(|approved| approved.contains(c)))
        })
        .cloned()
        .collect()
}

fn validate_draft(
    raw: &str,
    slug: &str,
    baseline: &[Vec<String>],
    response: &mut AiRemixResponse,
) -> Result<lian_core::SpaceManifest> {
    let (manifest, mut report) = parse_and_validate_space_toml(raw, baseline);
    if manifest.as_ref().is_some_and(|m| m.id != slug) {
        report
            .errors
            .push("Edited Space id must match the target slug".into());
        report.valid = false;
    }
    response.validation = report;
    ensure!(
        response.validation.valid,
        "{}",
        response.validation.errors.join("; ")
    );
    add_stage(
        response,
        "validate",
        "done",
        "Schema and argv sandbox validated",
    );
    manifest.context("Validated manifest missing")
}

fn package_digest(dir: &Path) -> Result<String> {
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    for name in ["space.toml", "README.md", ".remix.json"] {
        let raw = optional_package_file(&dir.join(name))?;
        digest.update(&[u8::from(raw.is_some())]);
        if let Some(raw) = raw {
            digest.update(&(raw.len() as u64).to_le_bytes());
            digest.update(raw.as_bytes());
        }
    }
    Ok(digest
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Bounded line LCS, with three context lines and no dependency or quadratic work on huge files.
fn unified_diff(original: &str, edited: &str) -> String {
    use std::fmt::Write as _;
    if original == edited {
        return String::new();
    }
    let old: Vec<_> = original.lines().collect();
    let new: Vec<_> = edited.lines().collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let a = &old[prefix..old.len() - suffix];
    let b = &new[prefix..new.len() - suffix];
    let mut ops: Vec<(char, &str)> = old[..prefix].iter().map(|s| (' ', *s)).collect();
    if a.len()
        .saturating_add(1)
        .saturating_mul(b.len().saturating_add(1))
        <= 1_000_000
    {
        let width = b.len() + 1;
        let mut lcs = vec![0u32; (a.len() + 1) * width];
        for i in (0..a.len()).rev() {
            for j in (0..b.len()).rev() {
                lcs[i * width + j] = if a[i] == b[j] {
                    1 + lcs[(i + 1) * width + j + 1]
                } else {
                    lcs[(i + 1) * width + j].max(lcs[i * width + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < a.len() || j < b.len() {
            if i < a.len() && j < b.len() && a[i] == b[j] {
                ops.push((' ', a[i]));
                i += 1;
                j += 1;
            } else if i < a.len()
                && (j == b.len() || lcs[(i + 1) * width + j] >= lcs[i * width + j + 1])
            {
                ops.push(('-', a[i]));
                i += 1;
            } else {
                ops.push(('+', b[j]));
                j += 1;
            }
        }
    } else {
        ops.extend(a.iter().map(|s| ('-', *s)));
        ops.extend(b.iter().map(|s| ('+', *s)));
    }
    ops.extend(old[old.len() - suffix..].iter().map(|s| (' ', *s)));
    let mut ranges = Vec::<(usize, usize)>::new();
    for (i, (op, _)) in ops.iter().enumerate().filter(|(_, (op, _))| *op != ' ') {
        let _ = op;
        let (start, end) = (i.saturating_sub(3), (i + 4).min(ops.len()));
        if let Some(last) = ranges.last_mut().filter(|last| start <= last.1) {
            last.1 = end;
        } else {
            ranges.push((start, end));
        }
    }
    let mut result = String::from("--- original/space.toml\n+++ draft/space.toml\n");
    let (mut old_line, mut new_line, mut cursor) = (1, 1, 0);
    for (start, end) in ranges {
        for (op, _) in &ops[cursor..start] {
            old_line += usize::from(*op != '+');
            new_line += usize::from(*op != '-');
        }
        let old_count = ops[start..end].iter().filter(|(op, _)| *op != '+').count();
        let new_count = ops[start..end].iter().filter(|(op, _)| *op != '-').count();
        let _ = writeln!(
            result,
            "@@ -{},{} +{},{} @@",
            old_line - usize::from(old_count == 0),
            old_count,
            new_line - usize::from(new_count == 0),
            new_count
        );
        for (op, line) in &ops[start..end] {
            if result.len() + line.len() > 32 * 1024 {
                result.push_str("... diff truncated ...\n");
                return result;
            }
            let _ = writeln!(result, "{op}{line}");
            old_line += usize::from(*op != '+');
            new_line += usize::from(*op != '-');
        }
        cursor = end;
    }
    result
}

pub fn detect_available_remix_agents() -> Vec<String> {
    [
        ("claude", "claude-code"),
        ("codex", "codex"),
        ("opencode", "opencode"),
    ]
    .into_iter()
    .filter(|(program, _)| executable_in_path(program).is_some())
    .map(|(_, agent)| agent.into())
    .collect()
}

fn agent_command(agent: Option<&str>, dir: &Path, prompt: &str) -> Result<(String, Command)> {
    if let Some(program) = std::env::var_os("LIAN_AI_REMIX_CMD").filter(|p| !p.is_empty()) {
        let program = program.to_string_lossy().into_owned();
        ensure!(
            !is_forbidden_shell_exec(&[program.clone()]),
            "AI Remix override must be an executable, not a shell"
        );
        let mut command = Command::new(&program);
        command.arg(dir).arg(prompt).kill_on_drop(true);
        return Ok(("custom".into(), command));
    }
    let agent = match agent {
        Some("auto") | None => ["claude", "codex", "opencode"]
            .into_iter()
            .find(|a| executable_in_path(a).is_some())
            .context("No local agent installed; install claude, codex or opencode")?,
        Some("claude-code") => "claude",
        Some(a @ ("claude" | "codex" | "opencode")) => a,
        Some(_) => bail!("Agent must be claude, codex, opencode or auto"),
    };
    let program = executable_in_path(agent).context("Requested local agent is not installed")?;
    let mut command = Command::new(program);
    match agent {
        "claude" => {
            command.arg("-p").arg(prompt);
        }
        "codex" => {
            command.arg("exec").arg(prompt);
        }
        _ => {
            command.arg("run").arg(prompt);
        }
    }
    command.kill_on_drop(true);
    Ok((agent.into(), command))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spaces::tests::{TestState, TEST_ENV};

    #[tokio::test]
    async fn preview_commit_without_regeneration_and_rollback_restore_revision_and_grants() {
        let _env = TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let fixture = TestState::new();
        let state = &fixture.state;
        let original: lian_core::SpaceManifest = toml::from_str(
            r#"
            schema = "lian.space/v1"
            id = "draft-smoke"
            name = "Original"
            tagline = "Review exact changes"
            version = "1.0.0"
            [[sources]]
            id = "tasks"
            source_ids = ["smoke"]
            [[extractors]]
            on_status = ["succeeded"]
            artifact_kind = "diff_summary"
            title_template = "{{task.title}}"
        "#,
        )
        .unwrap();
        let previous = state.spaces.save_manifest(state, original.clone()).unwrap();
        let mut task: lian_core::TaskItem = serde_json::from_value(serde_json::json!({
            "id": "smoke", "node_id": state.node.node_id, "source_id": "smoke", "kind": "test",
            "title": "Synthetic diff", "status": "succeeded", "severity": "info", "badge": "done", "summary": "", "updated_at": 1
        })).unwrap();
        state.spaces.apply_extractors(&mut task);
        assert!(task.artifacts[0].inferred);
        assert!(task.artifacts[0].uri.is_none() && task.artifacts[0].preview.is_none());
        let draft_id = uuid::Uuid::new_v4().to_string();
        let mut stage = StagingDir::draft(&draft_id).unwrap();
        let mut edited = original.clone();
        edited.name = "Reviewed draft".into();
        edited.permissions.exec = vec![vec!["git".into(), "--version".into()]];
        let lineage = RemixLineage {
            origin_repo: None,
            origin_sha: None,
            remixed_from: None,
            agent: Some("test".into()),
            prompt_history: vec![],
            created_at: 1,
            updated_at: 1,
        };
        write_package(&stage.0, &edited, None, &lineage).unwrap();
        let metadata = DraftMetadata {
            source_id: "draft-smoke".into(),
            target_id: "draft-smoke".into(),
            replace: true,
            pending_exec: edited.permissions.exec.clone(),
            source: previous,
            source_readme: None,
            package_digest: package_digest(&stage.0).unwrap(),
        };
        write_secret_file(
            &stage.0.join(".draft.json"),
            &serde_json::to_vec(&metadata).unwrap(),
        )
        .unwrap();
        stage.1 = true;
        let reviewed = read_package_file(&stage.0.join("space.toml")).unwrap();
        let mut req: AiRemixRequest = serde_json::from_value(serde_json::json!({
            "prompt": "", "agent": "not-an-agent", "commit_draft_id": draft_id
        }))
        .unwrap();
        let denied = state
            .explore
            .ai_remix_space(state, "draft-smoke", req.clone())
            .await
            .unwrap();
        assert!(!denied.ok && denied.requires_permission_approval);
        assert_eq!(state.spaces.get("draft-smoke").unwrap().manifest, original);
        req.approve_new_permissions = true;
        req.approved_exec = Some(edited.permissions.exec.clone());
        let committed = state
            .explore
            .ai_remix_space(state, "draft-smoke", req)
            .await
            .unwrap();
        assert!(committed.ok, "{:?}", committed.error);
        assert!(committed.rollback_available);
        assert!(committed.stages.iter().all(|stage| stage.step != "edit"));
        assert_eq!(
            read_package_file(&user_space_path("draft-smoke").unwrap().join("space.toml")).unwrap(),
            reviewed
        );
        assert!(!stage.0.exists());
        assert_eq!(
            committed.space.unwrap().approved_exec,
            edited.permissions.exec
        );
        let restored = state
            .spaces
            .rollback_space(state, "draft-smoke")
            .unwrap()
            .unwrap();
        assert_eq!(restored.manifest, original);
        assert!(restored.approved_exec.is_empty());
        assert!(state
            .spaces
            .rollback_space(state, "draft-smoke")
            .unwrap()
            .is_none());
        let diff = unified_diff(
            "name = 'Original'\nversion = '1'\n",
            "name = 'Reviewed'\nversion = '1'\n",
        );
        assert!(
            diff.contains("-name = 'Original'")
                && diff.contains("+name = 'Reviewed'")
                && diff.contains("@@ -1,2 +1,2 @@")
        );
    }

    #[tokio::test]
    async fn cancellation_kills_subprocess_and_rejects_staged_commit() {
        let flag = AtomicBool::new(false);
        let kill = Notify::new();
        #[cfg(unix)]
        let mut command = {
            let mut c = Command::new("sleep");
            c.arg("10");
            c
        };
        #[cfg(windows)]
        let mut command = {
            let mut c = Command::new("ping");
            c.args(["-n", "11", "127.0.0.1"]);
            c
        };
        #[cfg(any(unix, windows))]
        {
            let pid;
            // The cancellation notification is intentionally queued before collection begins.
            let child = command
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            pid = child.id().unwrap();
            flag.store(true, Ordering::Release);
            kill.notify_one();
            let result = crate::spaces::collect_output_inner(
                child,
                Duration::from_secs(15),
                Some((&flag, &kill)),
            )
            .await;
            assert!(result.unwrap_err().to_string().contains("cancelled"));
            #[cfg(unix)]
            {
                assert_eq!(unsafe { libc::kill(pid as i32, 0) }, -1);
            }
            #[cfg(windows)]
            {
                let _ = pid;
            }
        }
        let manager = ExploreManager {
            local: vec![],
            remote_url: None,
            remote: Arc::new(Mutex::new(RemoteCatalog::default())),
            jobs: Mutex::new(BTreeMap::new()),
        };
        let job = Arc::new(RemixJob::default());
        manager
            .jobs
            .lock()
            .unwrap()
            .insert("cancel-test".into(), job.clone());
        assert!(manager.cancel_ai_remix("cancel-test"));
        assert!(job.cancelled.load(Ordering::Acquire));
        assert!(!manager.cancel_ai_remix("missing"));
        let _env = TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let fixture = TestState::new();
        let state = &fixture.state;
        let original: lian_core::SpaceManifest = toml::from_str(
            r#"
            schema = "lian.space/v1"
            id = "cancel-smoke"
            name = "Original"
            tagline = "Cancel before swap"
            version = "1.0.0"
        "#,
        )
        .unwrap();
        state.spaces.save_manifest(state, original.clone()).unwrap();
        let stage = StagingDir::new("cancel-smoke").unwrap();
        let mut edited = original.clone();
        edited.name = "Must never commit".into();
        write_secret_file(
            &stage.0.join("space.toml"),
            toml::to_string(&edited).unwrap().as_bytes(),
        )
        .unwrap();
        let result = state.spaces.install_staged(
            state,
            "cancel-smoke",
            &stage.0,
            &[],
            true,
            None,
            Some(&job.cancelled),
        );
        assert!(result.unwrap_err().to_string().contains("cancelled"));
        assert_eq!(state.spaces.get("cancel-smoke").unwrap().manifest, original);
        assert!(!lian_core::data_dir()
            .join("space-rollbacks/cancel-smoke")
            .exists());
    }
}

fn executable_in_path(program: &str) -> Option<PathBuf> {
    for dir in std::env::split_paths(&std::env::var_os("PATH")?) {
        #[cfg(windows)]
        let candidates = [
            dir.join(format!("{program}.exe")),
            dir.join(format!("{program}.com")),
            dir.join(format!("{program}.cmd")),
            dir.join(format!("{program}.bat")),
            dir.join(program),
        ];
        #[cfg(not(windows))]
        let candidates = [dir.join(program)];
        for candidate in candidates {
            if let Ok(meta) = std::fs::metadata(&candidate) {
                if !meta.is_file() {
                    continue;
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if meta.permissions().mode() & 0o111 == 0 {
                        continue;
                    }
                }
                return Some(candidate);
            }
        }
    }
    None
}
