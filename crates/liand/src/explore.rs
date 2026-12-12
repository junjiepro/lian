use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use lian_core::{
    collect_space_exec_commands, is_forbidden_shell_exec, is_valid_space_slug, now_ms,
    parse_and_validate_space_toml, AiRemixRequest, AiRemixResponse, AiRemixStage,
    ExploreSpaceEntry, RemixLineage, RemixPromptEntry, RemixSpaceRequest, SpaceRecord,
    SpaceValidationReport,
};
use tokio::process::Command;

use crate::secrets::write_secret_file;
use crate::spaces::{
    ensure_slug, optional_package_file, private_dir, read_package_file, run_bounded,
    user_space_path, SpaceManager,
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
        }
    }

    pub fn list_catalog(
        &self,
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
            .install_staged(state, &slug, &stage.0, &exec, false, None)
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

    pub async fn ai_remix_space(
        &self,
        state: &AppState,
        source_id: &str,
        req: AiRemixRequest,
    ) -> Result<AiRemixResponse> {
        ensure_slug(source_id)?;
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
        let mut response = AiRemixResponse {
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
        };
        // StageGuard ensures failed edits, validation, permissions, swap and cancellation all clean up.
        let bundle = state.spaces.export_space(source_id)?;
        let stage = StagingDir::new(slug)?;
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
        add_stage(&mut response, "stage", "done", "Isolated package copied");
        let prompt = format!(
            "Edit only the isolated Lian Space at {}. Do not modify any live Space or other directory.\n\
             Schema lian.space/v1: schema,id,name,tagline,version (strings); category coding|ship|research|ops|personal; \
             attention.mode outcome_first|decisions_only|live_telemetry; permissions.observe/network string arrays, \
             git_read/notify booleans, exec argv arrays (no shells); sources selector(source_ids,tags,kinds) or cli(command must be in permissions.exec); \
             extractors on_status array, artifact_kind, title_template, summary_template with {{{{task.title}}}}/{{{{task.summary}}}}; \
             actions id,label,kind,command/target_agent/prompt/url; layout.preset artifact_gallery|decision_desk|bento|compare_branches.\n\
             Keep id exactly {slug:?}. No shell wrappers. README.md may be updated.\nUser request:\n{}",
            stage.0.join("space.toml").display(), req.prompt,
        );
        let (agent, mut command) = match agent_command(req.agent.as_deref(), &stage.0, &prompt) {
            Ok(chosen) => chosen,
            Err(error) => {
                fail_stage(&mut response, "edit", error.to_string());
                return Ok(response);
            }
        };
        command.current_dir(&stage.0).kill_on_drop(true);
        match run_bounded(&mut command, Duration::from_secs(45)).await {
            Ok((status, _, stderr)) if !status.success() => {
                fail_stage(
                    &mut response,
                    "edit",
                    format!(
                        "Local agent failed ({status}): {}",
                        stderr.chars().take(1024).collect::<String>()
                    ),
                );
                return Ok(response);
            }
            Err(error) => {
                fail_stage(&mut response, "edit", error.to_string());
                return Ok(response);
            }
            _ => add_stage(&mut response, "edit", "done", &agent),
        }
        let raw = match read_package_file(&stage.0.join("space.toml")) {
            Ok(raw) => raw,
            Err(error) => {
                fail_stage(&mut response, "validate", error.to_string());
                return Ok(response);
            }
        };
        let (manifest, mut report) = parse_and_validate_space_toml(&raw, &source.approved_exec);
        if manifest.as_ref().is_some_and(|m| m.id != slug) {
            report
                .errors
                .push("Edited Space id must match the target slug".into());
            report.valid = false;
        }
        response.validation = report;
        if !response.validation.valid {
            let error = response.validation.errors.join("; ");
            fail_stage(&mut response, "validate", error);
            return Ok(response);
        }
        add_stage(
            &mut response,
            "validate",
            "done",
            "Schema and argv sandbox validated",
        );
        response.pending_exec = response.validation.new_exec.clone();
        if !response.pending_exec.is_empty()
            && (!req.approve_new_permissions
                || req.approved_exec.as_ref().is_some_and(|approved| {
                    response.pending_exec.iter().any(|c| !approved.contains(c))
                }))
        {
            response.requires_permission_approval = true;
            fail_stage(
                &mut response,
                "permissions",
                "New exec commands require explicit approval; live Space unchanged".into(),
            );
            return Ok(response);
        }
        add_stage(
            &mut response,
            "permissions",
            "done",
            "No unapproved commands will go live",
        );
        let mut manifest = manifest.context("Validated manifest missing")?;
        if !replace {
            manifest.remixed_from = Some(source_id.into());
        }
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
            prompt: req.prompt,
            agent: Some(agent),
            created_at: now,
        });
        let readme = optional_package_file(&stage.0.join("README.md"))?;
        // Reconstruct only validated data files; agent-created symlinks, binaries and extra files never get installed.
        std::fs::remove_dir_all(&stage.0)?;
        private_dir(&stage.0)?;
        write_package(&stage.0, &manifest, readme.as_deref(), &lineage)?;
        let exec: Vec<_> = response
            .validation
            .requested_exec
            .iter()
            .filter(|c| source.approved_exec.contains(c) || req.approve_new_permissions)
            .cloned()
            .collect();
        match state.spaces.install_staged(
            state,
            slug,
            &stage.0,
            &exec,
            replace,
            Some((&source, bundle.readme.as_deref())),
        ) {
            Ok(record) => {
                response.ok = true;
                response.space = Some(record);
                response.pending_exec.clear();
                add_stage(&mut response, "swap", "done", "Live Space reloaded");
            }
            Err(error) => fail_stage(&mut response, "swap", error.to_string()),
        }
        Ok(response)
    }
}

struct StagingDir(PathBuf);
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
        Ok(Self(path))
    }
}
impl Drop for StagingDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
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

fn executable_in_path(program: &str) -> Option<PathBuf> {
    for dir in std::env::split_paths(&std::env::var_os("PATH")?) {
        #[cfg(windows)]
        let candidates = [dir.join(format!("{program}.exe")), dir.join(program)];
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
