use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{anyhow, bail, ensure, Context, Result};
use dashmap::DashMap;
use lian_core::{
    capsules_dir, now_ms, ClaimFilesRequest, ClaimFilesResponse, ContextCapsule, ContextEnv,
    DistillContextRequest, FileClaim, HandoffRequest, HandoffResult, PinContextRequest,
    SpaceContextSnapshot, SpaceMemoryNote, WsServerFrame, LCP_SCHEMA_V1,
};
use tokio::process::Command;

use crate::db::Db;
use crate::secrets::{write_handoff_file, write_secret_file};
use crate::spaces::{ensure_slug, private_dir, read_package_file, run_bounded};
use crate::state::AppState;

pub struct ContextManager {
    capsules: DashMap<String, ContextCapsule>,
    memory: DashMap<String, SpaceMemoryNote>,
    claims: DashMap<String, FileClaim>,
    claims_gate: Mutex<()>,
}

impl ContextManager {
    pub fn new(db: &Db) -> Result<Self> {
        let root = capsules_dir();
        private_dir(&root)?;
        let capsules = DashMap::new();
        for entry in std::fs::read_dir(&root)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let name = entry.file_name();
            let Some(id) = name.to_str().and_then(|s| s.strip_suffix(".json")) else {
                continue;
            };
            if ensure_slug(id).is_err() {
                continue;
            }
            if let Ok(capsule) = read_package_file(&entry.path())
                .and_then(|raw| Ok(serde_json::from_str::<ContextCapsule>(&raw)?))
            {
                if capsule.id == id
                    && capsule.schema == LCP_SCHEMA_V1
                    && capsule
                        .space_id
                        .as_deref()
                        .is_none_or(|s| ensure_slug(s).is_ok())
                {
                    crate::secrets::harden_file_permissions(&entry.path());
                    capsules.insert(id.into(), capsule);
                }
            }
        }
        let memory = DashMap::new();
        for note in db.load_space_memory(None)? {
            if ensure_slug(&note.id).is_ok() && ensure_slug(&note.space_id).is_ok() {
                memory.insert(note.id.clone(), note);
            }
        }
        Ok(Self {
            capsules,
            memory,
            claims: DashMap::new(),
            claims_gate: Mutex::new(()),
        })
    }

    pub fn list_capsules(&self, space_id: Option<&str>) -> Vec<ContextCapsule> {
        let mut out: Vec<_> = self
            .capsules
            .iter()
            .filter(|c| space_id.is_none_or(|id| c.space_id.as_deref() == Some(id)))
            .map(|c| c.value().clone())
            .collect();
        out.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        out
    }

    pub fn get_capsule(&self, id: &str) -> Option<ContextCapsule> {
        if ensure_slug(id).is_err() {
            return None;
        }
        self.capsules.get(id).map(|c| c.value().clone())
    }

    pub fn list_memory(&self, space_id: Option<&str>) -> Vec<SpaceMemoryNote> {
        let mut notes: Vec<_> = self
            .memory
            .iter()
            .filter(|n| space_id.is_none_or(|id| n.space_id == id))
            .map(|n| n.value().clone())
            .collect();
        notes.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        notes
    }

    pub fn list_claims(&self, space_id: Option<&str>) -> Vec<FileClaim> {
        let now = now_ms();
        self.claims.retain(|_, c| c.expires_at > now);
        let mut claims: Vec<_> = self
            .claims
            .iter()
            .filter(|c| space_id.is_none_or(|id| c.space_id == id))
            .map(|c| c.value().clone())
            .collect();
        claims.sort_by(|a, b| {
            a.claimed_at
                .cmp(&b.claimed_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        claims
    }

    pub fn read_space_context(&self, space_id: &str) -> Result<SpaceContextSnapshot> {
        ensure_slug(space_id)?;
        Ok(SpaceContextSnapshot {
            space_id: space_id.into(),
            notes: self.list_memory(Some(space_id)),
            capsules: self.list_capsules(Some(space_id)),
            file_claims: self.list_claims(Some(space_id)),
        })
    }

    pub async fn distill_task(
        &self,
        state: &AppState,
        req: DistillContextRequest,
    ) -> Result<ContextCapsule> {
        let task = state
            .tasks
            .get(&req.task_id)
            .map(|t| t.value().clone())
            .context("Task not found")?;
        ensure!(
            task.node_id == state.node.node_id,
            "Only local tasks can read local repository context"
        );
        let space_id = req.space_id.or(task.space_id.clone());
        if let Some(id) = &space_id {
            ensure_slug(id)?;
        }
        let mut capsule = ContextCapsule {
            schema: LCP_SCHEMA_V1.into(),
            id: format!("cap_{}", uuid::Uuid::new_v4().simple()),
            space_id,
            origin_agent: task.source_id.clone(),
            origin_task_id: task.id.clone(),
            goal: req
                .goal
                .filter(|g| !g.trim().is_empty())
                .unwrap_or_else(|| task.title.clone()),
            verified_facts: vec![],
            decisions: vec![],
            changed_files: vec![],
            artifact_ids: vec![],
            open_questions: compact_list(req.open_questions, 32),
            env: ContextEnv::default(),
            created_at: now_ms(),
        };
        capsule.goal = compact_text(&capsule.goal, 4096);
        for fact in req.verified_facts {
            push_unique(&mut capsule.verified_facts, &fact, 32);
        }
        push_unique(&mut capsule.verified_facts, &task.summary, 32);
        for metric in &task.metrics {
            push_unique(
                &mut capsule.verified_facts,
                &format!(
                    "{}: {}{}",
                    metric.label,
                    metric.value,
                    metric.unit.as_deref().unwrap_or_default()
                ),
                32,
            );
        }
        for artifact in task.artifacts.iter().filter(|a| !a.archived) {
            push_reference(&mut capsule.artifact_ids, &artifact.id, 128);
            let summary = if artifact.summary.trim().is_empty() {
                artifact.title.clone()
            } else {
                format!("{} — {}", artifact.title, artifact.summary)
            };
            push_unique(&mut capsule.verified_facts, &summary, 32);
            if let Some(uri) = artifact
                .uri
                .as_deref()
                .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
            {
                push_reference(&mut capsule.env.active_urls, uri, 32);
            }
        }
        for decision in req.decisions {
            push_unique(&mut capsule.decisions, &decision, 32);
        }
        if let Some(resolution) = task
            .payload
            .pointer("/_meta/decision_resolution")
            .or_else(|| task.payload.get("decision_resolution"))
            .and_then(|v| v.as_str())
        {
            push_unique(&mut capsule.decisions, resolution, 32);
        }
        if let Some(decision) = &task.decision {
            push_unique(&mut capsule.open_questions, &decision.question, 32);
        }
        if let Some(space_id) = &capsule.space_id {
            // Pinned notes are already in memory; distillation does not query SQLite.
            for note in self.list_memory(Some(space_id)) {
                match note.kind.as_str() {
                    "fact" => push_unique(&mut capsule.verified_facts, &note.content, 32),
                    "decision" => push_unique(&mut capsule.decisions, &note.content, 32),
                    _ => {}
                }
            }
        }
        if let Some(telemetry) = &task.telemetry {
            capsule.env.git_branch = telemetry.git_branch.clone();
            if let Some(cwd) = &telemetry.cwd {
                let cwd = PathBuf::from(cwd);
                let check = cwd.clone();
                if tokio::task::spawn_blocking(move || check.is_dir()).await? {
                    let (repo, branch, head, status) = tokio::join!(
                        git_read(&cwd, &["rev-parse", "--show-toplevel"]),
                        git_read(&cwd, &["rev-parse", "--abbrev-ref", "HEAD"]),
                        git_read(&cwd, &["rev-parse", "--short", "HEAD"]),
                        git_read(
                            &cwd,
                            &["status", "--porcelain=v1", "-z", "--untracked-files=normal"]
                        ),
                    );
                    capsule.env.repo_root = repo
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| s.trim().into());
                    if let Some(branch) = branch {
                        capsule.env.git_branch = Some(branch.trim().into());
                    }
                    capsule.env.git_head = head.map(|s| s.trim().into());
                    if let Some(status) = status {
                        capsule.changed_files = changed_paths(&status);
                    }
                }
            }
        }
        ensure_slug(&capsule.id)?;
        let path = capsules_dir().join(format!("{}.json", capsule.id));
        let saved = serde_json::to_vec_pretty(&capsule)?;
        ensure!(saved.len() <= 1024 * 1024, "Context capsule exceeds 1 MB");
        tokio::task::spawn_blocking(move || -> Result<()> {
            private_dir(&capsules_dir())?;
            write_secret_file(&path, &saved)?;
            Ok(())
        })
        .await??;
        state.mutate_task(&task.id, |current| {
            let mut current = current?;
            current.context_capsule_id = Some(capsule.id.clone());
            current.updated_at = now_ms();
            Some(current)
        }); // Commits through the same upsert/extractor/dirty-task path, preserving concurrent outcomes.
        self.capsules.insert(capsule.id.clone(), capsule.clone());
        state.broadcast(WsServerFrame::CapsuleCreated {
            capsule: capsule.clone(),
        });
        Ok(capsule)
    }

    pub async fn handoff(&self, state: &AppState, req: HandoffRequest) -> Result<HandoffResult> {
        ensure!(
            matches!(
                req.target_agent.as_str(),
                "codex" | "claude-code" | "claude" | "opencode" | "clipboard"
            ),
            "Unsupported handoff target agent"
        );
        let capsule = if let Some(id) = &req.capsule_id {
            ensure_slug(id)?;
            self.get_capsule(id).context("Capsule not found")?
        } else {
            self.distill_task(
                state,
                DistillContextRequest {
                    task_id: req.task_id.context("Provide capsule_id or task_id")?,
                    ..Default::default()
                },
            )
            .await?
        };
        ensure_slug(&capsule.id)?;
        let mut markdown = capsule.to_markdown();
        if let Some(prompt) = req.prompt.filter(|p| !p.trim().is_empty()) {
            ensure!(
                prompt.len() <= 32 * 1024,
                "Handoff instructions exceed 32 KB"
            );
            markdown.push_str("\n## Handoff Instructions\n\n");
            markdown.push_str(prompt.trim());
            markdown.push('\n');
        }
        ensure!(markdown.len() <= 1024 * 1024, "Handoff packet exceeds 1 MB");
        let content = markdown.clone();
        let repo = capsule.env.repo_root.clone().map(PathBuf::from);
        let fallback = capsules_dir().join(format!("{}.md", capsule.id));
        let handoff_file = tokio::task::spawn_blocking(move || -> Result<PathBuf> {
            if let Some(repo) = repo.filter(|p| crate::spaces::ensure_real_dir(p).is_ok()) {
                let path = repo.join(".lian-handoff.md");
                if write_handoff_file(&path, content.as_bytes()).is_ok() {
                    return Ok(path);
                }
            }
            private_dir(&capsules_dir())?;
            write_secret_file(&fallback, content.as_bytes())?;
            Ok(fallback)
        })
        .await??;
        let file = handoff_file.to_string_lossy().into_owned();
        let prompt = format!("Read {file} and continue the task.");
        // Launches are detached with stdin closed; use each CLI's noninteractive prompt mode.
        let command = match req.target_agent.as_str() {
            "clipboard" => vec![],
            "codex" => vec!["codex".into(), "exec".into(), prompt],
            "opencode" => vec!["opencode".into(), "run".into(), prompt],
            _ => vec!["claude".into(), "-p".into(), prompt],
        };
        // Display only: the actual launch uses exact argv, never this shell-like projection.
        let command_display = command
            .iter()
            .map(|arg| serde_json::to_string(arg).unwrap_or_default())
            .collect::<Vec<_>>()
            .join(" ");
        let mut result = HandoffResult {
            ok: true,
            capsule,
            target_agent: req.target_agent,
            handoff_file: file,
            markdown,
            command,
            command_display,
            launched: false,
            message: if req.launch {
                "Handoff packet ready".into()
            } else {
                "Handoff packet ready; launch command prepared".into()
            },
        };
        if result.command.is_empty() {
            result.message = "Handoff packet ready to copy".into();
        } else if req.launch {
            let mut child = Command::new(&result.command[0]);
            child
                .args(&result.command[1..])
                .kill_on_drop(true)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            if let Some(repo) = &result.capsule.env.repo_root {
                child.current_dir(repo);
            }
            #[cfg(unix)]
            {
                child.process_group(0);
            }
            #[cfg(windows)]
            {
                child.creation_flags(0x0000_0008 | 0x0000_0200);
            } // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
            match child.spawn() {
                Ok(mut child) => {
                    result.launched = true;
                    result.message = "Target agent launched with handoff packet".into();
                    // Detached from the request, but reaped and killed if the daemon shuts down.
                    tokio::spawn(async move {
                        let _ = child.wait().await;
                    });
                }
                Err(error) => {
                    result.ok = false;
                    result.message =
                        format!("Handoff packet ready, but target agent could not launch: {error}");
                }
            }
        }
        Ok(result)
    }

    pub fn pin_note(&self, state: &AppState, req: PinContextRequest) -> Result<SpaceMemoryNote> {
        let space_id = resolve_space_id(state, req.space_id, req.task_id.as_deref())?;
        ensure!(
            matches!(req.kind.as_str(), "fact" | "decision" | "question" | "note"),
            "Note kind must be fact, decision, question or note"
        );
        ensure!(
            !req.content.trim().is_empty() && req.content.len() <= 16 * 1024,
            "Note must be 1–16384 bytes"
        );
        let note = SpaceMemoryNote {
            id: format!("note_{}", uuid::Uuid::new_v4().simple()),
            space_id,
            kind: req.kind,
            content: req.content.trim().into(),
            source_agent: req.source_agent,
            task_id: req.task_id,
            created_at: now_ms(),
        };
        state
            .db
            .lock()
            .map_err(|_| anyhow!("SQLite mutex poisoned"))?
            .save_space_memory_note(&note)?;
        self.memory.insert(note.id.clone(), note.clone());
        Ok(note)
    }

    pub fn claim_files(
        &self,
        state: &AppState,
        req: ClaimFilesRequest,
    ) -> Result<ClaimFilesResponse> {
        let space_id = resolve_space_id(state, req.space_id, req.task_id.as_deref())?;
        ensure!(
            !req.agent.trim().is_empty() && req.agent.len() <= 256,
            "Agent name is required (max 256 bytes)"
        );
        ensure!(
            !req.files.is_empty() && req.files.len() <= 256,
            "Claim must contain 1–256 files"
        );
        let mut files = Vec::new();
        for path in req.files {
            ensure!(
                path.len() <= 4096 && !path.contains('\0'),
                "Invalid claimed file path"
            );
            let normalized = normalize_claim_path(&path)?;
            if !files.contains(&normalized) {
                files.push(normalized);
            }
        }
        let now = now_ms();
        let claim = FileClaim {
            id: format!("claim_{}", uuid::Uuid::new_v4().simple()),
            space_id,
            agent: req.agent,
            task_id: req.task_id,
            files,
            note: req.note,
            claimed_at: now,
            expires_at: now
                .saturating_add(req.ttl_secs.unwrap_or(300).clamp(1, 86_400) as i64 * 1000),
        };
        let _guard = self.claims_gate.lock().unwrap_or_else(|e| e.into_inner());
        self.claims.retain(|_, c| c.expires_at > now);
        let mut conflicts: Vec<_> = self
            .claims
            .iter()
            .filter(|c| {
                c.space_id == claim.space_id
                    && (c.agent != claim.agent || c.task_id != claim.task_id)
                    && c.files
                        .iter()
                        .any(|a| claim.files.iter().any(|b| paths_overlap(a, b)))
            })
            .map(|c| c.value().clone())
            .collect();
        conflicts.sort_by(|a, b| a.id.cmp(&b.id));
        self.claims.insert(claim.id.clone(), claim.clone());
        Ok(ClaimFilesResponse {
            ok: conflicts.is_empty(),
            claim,
            conflicts,
        })
    }
}

fn resolve_space_id(
    state: &AppState,
    explicit: Option<String>,
    task_id: Option<&str>,
) -> Result<String> {
    let id = explicit
        .or_else(|| task_id.and_then(|id| state.tasks.get(id).and_then(|t| t.space_id.clone())))
        .unwrap_or_else(|| "default".into());
    ensure_slug(&id)?;
    Ok(id)
}

fn compact_text(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.len() <= max {
        return text.into();
    }
    let mut end = max.saturating_sub(3);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}
fn push_unique(out: &mut Vec<String>, text: &str, max: usize) {
    if out.len() >= max || text.trim().is_empty() {
        return;
    }
    let text = compact_text(text, 1024);
    if !out.contains(&text) {
        out.push(text);
    }
}
fn push_reference(out: &mut Vec<String>, text: &str, max: usize) {
    // Never truncate ids, URLs or filenames into a different (invalid) reference.
    if out.len() < max && !text.is_empty() && text.len() <= 4096 && !out.iter().any(|s| s == text) {
        out.push(text.into());
    }
}
fn compact_list(items: Vec<String>, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    for text in items {
        push_unique(&mut out, &text, max);
    }
    out
}

async fn git_read(cwd: &Path, args: &[&str]) -> Option<String> {
    let mut command = Command::new("git");
    command
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
        ])
        .args(args)
        .current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .kill_on_drop(true);
    let (status, stdout, _) = run_bounded(&mut command, Duration::from_secs(2))
        .await
        .ok()?;
    status.success().then_some(stdout)
}

fn changed_paths(status: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut entries = status.split('\0');
    while let Some(entry) = entries.next() {
        if entry.len() < 4 || !entry.is_char_boundary(3) {
            continue;
        }
        push_reference(&mut out, &entry[3..], 128);
        if entry.as_bytes()[..2]
            .iter()
            .any(|c| matches!(c, b'R' | b'C'))
        {
            if let Some(from) = entries.next() {
                push_reference(&mut out, from, 128);
            }
        }
    }
    out.sort();
    out
}

fn normalize_claim_path(path: &str) -> Result<String> {
    let path = path.trim().replace('\\', "/");
    let absolute = path.starts_with('/');
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                ensure!(parts.pop().is_some(), "Claim path escapes its root");
            }
            _ => parts.push(part),
        }
    }
    if parts.is_empty() {
        bail!("Claimed file path must not be empty");
    }
    let mut normalized = format!("{}{}", if absolute { "/" } else { "" }, parts.join("/"));
    if normalized.as_bytes().get(1) == Some(&b':') {
        normalized.make_ascii_lowercase();
    }
    Ok(normalized)
}
fn paths_overlap(a: &str, b: &str) -> bool {
    a == b
        || a.strip_prefix(b).is_some_and(|s| s.starts_with('/'))
        || b.strip_prefix(a).is_some_and(|s| s.starts_with('/'))
}
