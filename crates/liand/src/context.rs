use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, bail, ensure, Context, Result};
use dashmap::DashMap;
use lian_core::{
    capsules_dir, now_ms, redact_text, redact_text_bounded, ClaimFilesRequest, ClaimFilesResponse,
    ContextCapsule, ContextEnv, CreateReceiptRequest, DistillContextRequest, FileClaim,
    HandoffRequest, HandoffResult, PinContextRequest, ReceiptFormat, ReceiptResult, RedactOptions,
    RedactionReport, SpaceContextSnapshot, SpaceMemoryNote, TaskItem, WsServerFrame, LCP_SCHEMA_V1,
};
use tokio::process::Command;

use crate::db::Db;
use crate::secrets::write_secret_file;
use crate::spaces::{ensure_slug, private_dir, read_package_file, run_bounded};
use crate::state::AppState;

pub struct ContextManager {
    capsules: DashMap<String, ContextCapsule>,
    memory: DashMap<String, SpaceMemoryNote>,
    claims: DashMap<String, FileClaim>,
    claims_gate: Mutex<()>,
    storage_gate: Arc<Mutex<()>>,
}

impl ContextManager {
    pub fn new(db: &Db) -> Result<Self> {
        let root = capsules_dir();
        private_dir(&root)?;
        prune_packet_files(&root, "json", 200)?;
        let handoffs = lian_core::data_dir().join("handoffs");
        private_dir(&handoffs)?;
        prune_packet_files(&handoffs, "md", 200)?;
        db.prune_space_memory()?;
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
            storage_gate: Arc::new(Mutex::new(())),
        })
    }

    pub fn list_capsules(&self, space_id: Option<&str>) -> Vec<ContextCapsule> {
        let mut out: Vec<_> = self
            .capsules
            .iter()
            .filter(|c| space_id.is_none_or(|id| c.space_id.as_deref() == Some(id)))
            .map(|c| c.value().clone())
            .collect();
        out.sort_unstable_by(|a, b| {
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
        notes.sort_unstable_by(|a, b| {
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
        claims.sort_unstable_by(|a, b| {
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
        let transcript_task = task.clone();
        let transcript =
            tokio::task::spawn_blocking(move || transcript_context(&transcript_task)).await?;
        let mut capsule = ContextCapsule {
            schema: LCP_SCHEMA_V1.into(),
            id: format!("cap_{}", uuid::Uuid::new_v4().simple()),
            space_id,
            origin_agent: task.source_id.clone(),
            origin_task_id: task.id.clone(),
            goal: req
                .goal
                .filter(|g| !g.trim().is_empty())
                .or(transcript.goal)
                .unwrap_or_else(|| task.title.clone()),
            verified_facts: vec![],
            decisions: vec![],
            changed_files: vec![],
            artifact_ids: vec![],
            open_questions: compact_list(req.open_questions, 32),
            constraints: transcript.constraints,
            rejected_paths: transcript.rejected_paths,
            test_verdicts: transcript.test_verdicts,
            diff_hunks: vec![],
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
        capsule.env.git_branch = task.telemetry.as_ref().and_then(|t| t.git_branch.clone());
        let cwd = task
            .telemetry
            .as_ref()
            .and_then(|t| t.cwd.clone())
            .or_else(|| {
                task.payload
                    .get("repo_root")
                    .or_else(|| task.payload.get("cwd"))
                    .and_then(|v| v.as_str())
                    .map(str::to_owned)
            })
            .or(transcript.cwd);
        if let Some(cwd) = cwd {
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
        let mut diff_redactions = RedactionReport::default();
        if let Some(repo) = capsule.env.repo_root.as_deref() {
            if let Some(diff) = git_diff(Path::new(repo)).await {
                let (diff, report) = redact_text_bounded(
                    &diff,
                    RedactOptions {
                        anonymize_paths: false,
                    },
                    DIFF_LIMIT,
                );
                if !diff.trim().is_empty() {
                    capsule.diff_hunks.push(diff);
                    diff_redactions = report;
                }
            }
        }
        ensure_slug(&capsule.id)?;
        let path = capsules_dir().join(format!("{}.json", capsule.id));
        let mut saved = serde_json::to_value(&capsule)?;
        // Private provenance stays in the local file, never the public Capsule/WS schema.
        saved["_lian_diff_redactions"] = serde_json::to_value(diff_redactions)?;
        let saved = serde_json::to_vec_pretty(&saved)?;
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
        {
            let _guard = self.storage_gate.lock().unwrap_or_else(|e| e.into_inner());
            self.capsules.insert(capsule.id.clone(), capsule.clone());
            while self.capsules.len() > 200 {
                let oldest = self
                    .capsules
                    .iter()
                    .min_by(|a, b| {
                        a.created_at
                            .cmp(&b.created_at)
                            .then_with(|| b.key().cmp(a.key()))
                    })
                    .map(|c| c.key().clone())
                    .expect("capsule exists");
                self.capsules.remove(&oldest);
                if let Err(error) =
                    std::fs::remove_file(capsules_dir().join(format!("{oldest}.json")))
                {
                    tracing::warn!("Could not prune context capsule: {error}");
                }
            }
        }
        state.broadcast(WsServerFrame::CapsuleCreated {
            capsule: capsule.clone(),
        });
        Ok(capsule)
    }

    pub async fn create_receipt(
        &self,
        state: &Arc<AppState>,
        req: CreateReceiptRequest,
    ) -> Result<ReceiptResult> {
        let mut capsule = if let Some(id) = req.capsule_id {
            ensure_slug(&id)?;
            self.get_capsule(&id).context("Capsule not found")?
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
        let diff_redactions = if req.include_diff && !capsule.diff_hunks.is_empty() {
            let path = capsules_dir().join(format!("{}.json", capsule.id));
            tokio::task::spawn_blocking(move || {
                read_package_file(&path)
                    .ok()
                    .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
                    .and_then(|stored| stored.get("_lian_diff_redactions").cloned())
                    .and_then(|report| serde_json::from_value::<RedactionReport>(report).ok())
                    .unwrap_or_default()
            })
            .await
            .unwrap_or_default()
        } else {
            capsule.diff_hunks.clear();
            RedactionReport::default()
        };
        let report = redact_capsule(
            &mut capsule,
            RedactOptions {
                anonymize_paths: req.anonymize_paths,
            },
            diff_redactions,
        );
        let mut result = ReceiptResult {
            capsule_id: capsule.id.clone(),
            task_id: capsule.origin_task_id.clone(),
            format: req.format,
            content: String::new(),
            redactions_applied: report.count,
            redaction_categories: report.categories,
            created_at: now_ms(),
        };
        result.content = match req.format {
            ReceiptFormat::Json => serde_json::to_string_pretty(&serde_json::json!({
                "capsule": capsule, "capsule_id": result.capsule_id, "task_id": result.task_id,
                "format": result.format, "redactions_applied": result.redactions_applied,
                "redaction_categories": result.redaction_categories, "created_at": result.created_at,
                "redaction_note": RECEIPT_REDACTIONS_NOTE,
            }))?,
            ReceiptFormat::Markdown | ReceiptFormat::Pr => {
                let diff = if req.format == ReceiptFormat::Pr {
                    std::mem::take(&mut capsule.diff_hunks)
                } else {
                    vec![]
                };
                let packet = capsule.to_markdown();
                let mut markdown = if req.format == ReceiptFormat::Pr {
                    format!(
                        "## Summary\n\n{}",
                        packet
                            .split_once("\n\n")
                            .map_or(packet.as_str(), |(_, body)| body)
                    )
                } else {
                    packet.replacen("# Lian Context Packet", "# Lian Redacted Receipt", 1)
                };
                if !diff.is_empty() {
                    markdown.push_str("\n<details><summary>Diff (redacted)</summary>\n\n```diff\n");
                    for hunk in diff {
                        markdown.push_str(&hunk);
                        if !hunk.ends_with('\n') {
                            markdown.push('\n');
                        }
                    }
                    markdown.push_str("```\n\n</details>\n");
                }
                markdown.push_str(&format!("\n---\n\nReceipt: {} · Created (Unix ms): {}\n\nRedactions applied: {}{}\n\n{}\n\nReview before sharing; transcript and diff excerpts are bounded.\n",
                    result.capsule_id, result.created_at, result.redactions_applied,
                    if result.redaction_categories.is_empty() { String::new() }
                    else { format!(" ({})", result.redaction_categories.join(", ")) }, RECEIPT_REDACTIONS_NOTE));
                markdown
            }
        };
        Ok(result)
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
        // A fresh packet even for repeated handoffs of the same capsule; never write into a repo.
        let root = lian_core::data_dir().join("handoffs");
        let path = root.join(format!(
            "{}-{}.md",
            capsule.id,
            uuid::Uuid::new_v4().simple()
        ));
        let gate = self.storage_gate.clone();
        let handoff_file = tokio::task::spawn_blocking(move || -> Result<PathBuf> {
            let _guard = gate.lock().unwrap_or_else(|e| e.into_inner());
            private_dir(&root)?;
            write_secret_file(&path, content.as_bytes())?;
            prune_packet_files(&root, "md", 200)?;
            Ok(path)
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
            exit_code: None,
            output_excerpt: None,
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
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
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
                    let output = Arc::new(Mutex::new(Vec::new()));
                    let stdout = tokio::spawn(capture_launch_output(
                        child.stdout.take().expect("stdout pipe"),
                        output.clone(),
                    ));
                    let stderr = tokio::spawn(capture_launch_output(
                        child.stderr.take().expect("stderr pipe"),
                        output.clone(),
                    ));
                    // Yield to the runtime while detecting PATH/config/fast-exit failures.
                    match tokio::time::timeout(Duration::from_millis(300), child.wait()).await {
                        Ok(Ok(status)) => {
                            let _ = tokio::time::timeout(Duration::from_millis(50), async {
                                while !stdout.is_finished() || !stderr.is_finished() {
                                    tokio::task::yield_now().await;
                                }
                            })
                            .await;
                            stdout.abort();
                            stderr.abort();
                            result.exit_code = status.code();
                            result.ok = status.success();
                            result.launched = status.success();
                            result.message =
                                format!("Target agent exited during startup ({status})");
                        }
                        Ok(Err(error)) => {
                            stdout.abort();
                            stderr.abort();
                            result.ok = false;
                            result.message =
                                format!("Could not observe target agent startup: {error}");
                        }
                        Err(_) => {
                            result.launched = true;
                            result.message = "Target agent started; still running after startup check (completion not yet known)".into();
                            // Keep draining bounded output and reap the process without tying it to the request.
                            let later_output = output.clone();
                            let launch_command = result.command_display.clone();
                            tokio::spawn(async move {
                                if let Ok(status) = child.wait().await {
                                    if !status.success() {
                                        tracing::warn!(command = %launch_command, %status, output = ?launch_excerpt(&later_output), "Handoff agent exited unsuccessfully");
                                    }
                                }
                                stdout.abort();
                                stderr.abort();
                            });
                        }
                    }
                    result.output_excerpt = launch_excerpt(&output);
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
        let _guard = self.storage_gate.lock().unwrap_or_else(|e| e.into_inner());
        state
            .db
            .lock()
            .map_err(|_| anyhow!("SQLite mutex poisoned"))?
            .save_space_memory_note(&note)?;
        self.memory.insert(note.id.clone(), note.clone());
        while self.memory.len() > 500 {
            let oldest = self
                .memory
                .iter()
                .min_by(|a, b| {
                    a.created_at
                        .cmp(&b.created_at)
                        .then_with(|| b.key().cmp(a.key()))
                })
                .map(|n| n.key().clone())
                .expect("note exists");
            self.memory.remove(&oldest);
        }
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
        conflicts.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        self.claims.insert(claim.id.clone(), claim.clone());
        Ok(ClaimFilesResponse {
            ok: conflicts.is_empty(),
            claim,
            conflicts,
        })
    }
}

const TRANSCRIPT_LIMIT: usize = 256 * 1024;
const DIFF_LIMIT: usize = 16 * 1024;
const RECEIPT_REDACTIONS_NOTE: &str = "Counts this export pass plus recorded distillation redactions for included diff hunks. Legacy redactions without provenance are not inferred.";

fn redact_capsule(
    capsule: &mut ContextCapsule,
    opts: RedactOptions,
    mut report: RedactionReport,
) -> RedactionReport {
    let mut redact = |text: &mut String| {
        let (redacted, found) = redact_text(text, opts);
        *text = redacted;
        report.count += found.count;
        for category in found.categories {
            if !report.categories.contains(&category) {
                report.categories.push(category);
            }
        }
    };
    for text in [
        &mut capsule.schema,
        &mut capsule.id,
        &mut capsule.origin_agent,
        &mut capsule.origin_task_id,
        &mut capsule.goal,
    ] {
        redact(text);
    }
    for text in [
        &mut capsule.space_id,
        &mut capsule.env.repo_root,
        &mut capsule.env.git_branch,
        &mut capsule.env.git_head,
    ]
    .into_iter()
    .flatten()
    {
        redact(text);
    }
    for items in [
        &mut capsule.verified_facts,
        &mut capsule.decisions,
        &mut capsule.changed_files,
        &mut capsule.artifact_ids,
        &mut capsule.open_questions,
        &mut capsule.env.active_urls,
        &mut capsule.constraints,
        &mut capsule.rejected_paths,
        &mut capsule.test_verdicts,
        &mut capsule.diff_hunks,
    ] {
        for text in items {
            redact(text);
        }
    }
    report.categories.sort_unstable();
    report
}

#[derive(Default)]
struct TranscriptContext {
    goal: Option<String>,
    constraints: Vec<String>,
    rejected_paths: Vec<String>,
    test_verdicts: Vec<String>,
    cwd: Option<String>,
    calls: HashMap<String, String>,
}

impl TranscriptContext {
    fn user_prompt(&mut self, mut text: &str) {
        text = text.trim();
        // CLI-injected environment/instruction envelopes are not the user's task goal.
        loop {
            let tag = ["system-reminder", "environment_context"]
                .into_iter()
                .find(|tag| text.starts_with(&format!("<{tag}>")));
            let Some(tag) = tag else {
                break;
            };
            let end = format!("</{tag}>");
            let Some(at) = text.find(&end) else {
                return;
            };
            text = text[at + end.len()..].trim();
        }
        if text.is_empty()
            || text.starts_with("# AGENTS.md instructions")
            || matches!(
                text.to_ascii_lowercase().as_str(),
                "continue" | "yes" | "ok"
            )
        {
            return;
        }
        if self.goal.is_none() {
            self.goal = Some(compact_text(text, 4096));
        }
        for line in text.lines() {
            let lower = line.to_ascii_lowercase();
            if [
                "must",
                "do not",
                "don't",
                "never",
                "only ",
                "constraint",
                "keep ",
                "avoid ",
                "no new",
                "必须",
                "不要",
                "禁止",
                "仅",
                "保持",
                "不得",
                "不能",
            ]
            .iter()
            .any(|word| lower.contains(word))
            {
                push_unique(&mut self.constraints, line, 16);
            }
        }
    }

    fn observe(&mut self, record: &serde_json::Value) {
        let body = ["item", "message", "payload"]
            .into_iter()
            .filter_map(|key| record.get(key))
            .find(|v| v.is_object())
            .unwrap_or(record);
        if self.cwd.is_none() {
            self.cwd = body
                .get("cwd")
                .or_else(|| record.get("cwd"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty() && s.len() <= 4096)
                .map(str::to_owned);
        }
        let kind = body
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let role = body
            .get("role")
            .or_else(|| record.get("type"))
            .and_then(|v| v.as_str());
        if role == Some("user") || kind == "user_message" {
            let text = json_text(
                body.get("content")
                    .or_else(|| body.get("message"))
                    .or_else(|| body.get("text")),
            );
            self.user_prompt(&text);
        }
        self.observe_tool(body, record);
        if let Some(blocks) = body.get("content").and_then(|v| v.as_array()) {
            for block in blocks {
                self.observe_tool(block, record);
            }
        }
    }

    fn observe_tool(&mut self, body: &serde_json::Value, record: &serde_json::Value) {
        let kind = body
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        if matches!(kind, "tool_use" | "function_call" | "custom_tool_call") {
            let id = body
                .get("call_id")
                .or_else(|| body.get("id"))
                .and_then(|v| v.as_str());
            if let Some(id) = id.filter(|id| id.len() <= 256) {
                let arguments = body
                    .get("arguments")
                    .and_then(|v| v.as_str())
                    .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok());
                let input = body
                    .get("input")
                    .or(arguments.as_ref())
                    .or_else(|| body.get("arguments"));
                let name = body.get("name").and_then(|v| v.as_str()).unwrap_or("Tool");
                if self.calls.len() < 64 {
                    self.calls.insert(id.into(), tool_description(name, input));
                }
            }
        } else if matches!(kind, "tool_result" | "function_call_output") {
            let id = body
                .get("tool_use_id")
                .or_else(|| body.get("call_id"))
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let label = self
                .calls
                .remove(id)
                .unwrap_or_else(|| "Tool (call outside retained transcript)".into());
            let output = json_text(body.get("output").or_else(|| body.get("content")));
            self.tool_result(
                &label,
                &output,
                body,
                record.get("toolUseResult").unwrap_or(record),
            );
        } else if kind == "command_execution" || kind == "tool" {
            let state = body.get("state").unwrap_or(body);
            let status = state
                .get("status")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            if !matches!(status, "completed" | "failed" | "error" | "succeeded")
                && body.get("exit_code").is_none()
                && !record
                    .get("type")
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| matches!(s, "item.completed" | "item.failed"))
            {
                return;
            }
            let name = body
                .get("tool")
                .and_then(|v| v.as_str())
                .unwrap_or("Command");
            let label = tool_description(name, state.get("input").or(Some(body)));
            let output = json_text(
                state
                    .get("output")
                    .or_else(|| state.get("error"))
                    .or_else(|| body.get("aggregated_output")),
            );
            self.tool_result(&label, &output, state, body);
        }
    }

    fn tool_result(
        &mut self,
        label: &str,
        output: &str,
        body: &serde_json::Value,
        extra: &serde_json::Value,
    ) {
        let lower = output.to_ascii_lowercase();
        let code = [body, extra]
            .into_iter()
            .find_map(|v| {
                v.get("exit_code")
                    .or_else(|| v.get("exitCode"))
                    .and_then(|v| v.as_i64())
            })
            .or_else(|| output_exit_code(&lower));
        let failed = code.is_some_and(|code| code != 0)
            || [body, extra].iter().any(|v| {
                v.get("is_error").and_then(|v| v.as_bool()) == Some(true)
                    || v.get("status")
                        .and_then(|v| v.as_str())
                        .is_some_and(|s| matches!(s, "failed" | "error"))
            })
            || [
                "test result: failed",
                "command failed",
                "error[e",
                "build failed",
                "compilation failed",
            ]
            .iter()
            .any(|s| lower.contains(s));
        let outcome = match (failed, code) {
            (true, Some(code)) => format!("failed (exit {code})"),
            (true, None) => "failed".into(),
            (false, Some(code)) => format!("exit {code}"),
            (false, None) => "completed (exit code not reported)".into(),
        };
        let verdict = format!(
            "{label} — {outcome}{}",
            if output.trim().is_empty() {
                String::new()
            } else {
                format!(": {}", compact_text(output, 512))
            }
        );
        if failed {
            push_unique(&mut self.rejected_paths, &verdict, 16);
        }
        if check_command(label) || lower.contains("test result:") {
            push_unique(&mut self.test_verdicts, &verdict, 16);
        }
    }
}

fn json_text(value: Option<&serde_json::Value>) -> String {
    match value {
        Some(serde_json::Value::String(text)) => text.clone(),
        Some(serde_json::Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|block| {
                block
                    .as_str()
                    .or_else(|| block.get("text").and_then(|v| v.as_str()))
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn tool_description(name: &str, input: Option<&serde_json::Value>) -> String {
    let argument = input
        .and_then(|v| {
            v.get("command")
                .or_else(|| v.get("cmd"))
                .or_else(|| v.get("file_path"))
                .or_else(|| v.get("path"))
        })
        .or(input);
    let text = json_text(argument);
    if text.is_empty() {
        compact_text(name, 1024)
    } else {
        compact_text(&format!("{name}: {text}"), 1024)
    }
}

fn check_command(command: &str) -> bool {
    let lower = command.to_ascii_lowercase();
    let words: Vec<_> = lower
        .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-'))
        .filter(|w| !w.is_empty())
        .collect();
    words
        .iter()
        .any(|w| matches!(*w, "pytest" | "ctest" | "tsc" | "eslint"))
        || words.windows(2).any(|w| {
            matches!(
                w[0],
                "cargo" | "nsh" | "npm" | "pnpm" | "yarn" | "go" | "dotnet" | "ruff" | "make"
            ) && matches!(w[1], "test" | "build" | "check" | "lint")
        })
        || words.windows(3).any(|w| {
            matches!(w[0], "npm" | "pnpm" | "yarn")
                && w[1] == "run"
                && matches!(w[2], "test" | "build" | "check" | "lint")
        })
}

fn output_exit_code(output: &str) -> Option<i64> {
    [
        "exit code",
        "exited with code",
        "exit status",
        "exited with status",
    ]
    .into_iter()
    .find_map(|marker| {
        let tail = &output[output.find(marker)? + marker.len()..];
        tail.trim_start_matches(|c: char| c.is_ascii_whitespace() || matches!(c, ':' | '='))
            .split(|c: char| !c.is_ascii_digit() && c != '-')
            .next()?
            .parse()
            .ok()
    })
}

fn transcript_context(task: &TaskItem) -> TranscriptContext {
    let mut context = TranscriptContext::default();
    let home = dirs::home_dir();
    for key in ["session_file", "transcript_path"] {
        if let Some(path) = task
            .payload
            .get(key)
            .and_then(|v| v.as_str())
            .filter(|p| p.len() <= 4096)
        {
            let path =
                if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
                    home.as_ref()
                        .map(|home| home.join(rest))
                        .unwrap_or_else(|| PathBuf::from(path))
                } else {
                    PathBuf::from(path)
                };
            if let Some(text) = transcript_tail(&path) {
                observe_transcript(&mut context, &text);
                return context;
            }
        }
    }
    let session = task
        .payload
        .get("session_id")
        .or_else(|| task.payload.get("sessionId"))
        .and_then(|v| v.as_str())
        .or_else(|| task.id.split_once(':').map(|(_, id)| id));
    let Some(session) = session.filter(|s| {
        !s.is_empty()
            && s.len() <= 256
            && !matches!(*s, "." | "..")
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    }) else {
        return context;
    };
    let Some(home) = home else {
        return context;
    };
    if task.source_id == "opencode" {
        let _ = opencode_transcript(
            &home.join(".local/share/opencode/opencode.db"),
            session,
            &mut context,
        );
        return context;
    }
    let mut budget = 4096;
    let path = find_transcript(
        &home.join(".claude/projects"),
        session,
        1,
        &mut budget,
        false,
    )
    .or_else(|| {
        let path = home
            .join(".claude/sessions")
            .join(format!("{session}.jsonl"));
        path.is_file().then_some(path)
    })
    .or_else(|| find_transcript(&home.join(".codex/sessions"), session, 8, &mut 4096, true));
    if let Some(text) = path.as_deref().and_then(transcript_tail) {
        observe_transcript(&mut context, &text);
    }
    context
}

fn observe_transcript(context: &mut TranscriptContext, text: &str) {
    for line in text.lines() {
        if let Ok(record) = serde_json::from_str::<serde_json::Value>(line) {
            context.observe(&record);
        }
    }
}

fn transcript_tail(path: &Path) -> Option<String> {
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    if metadata.len() > TRANSCRIPT_LIMIT as u64 {
        // Keep the original user goal as well as recent outcomes, within one 256 KiB budget.
        const HEAD_LIMIT: usize = 32 * 1024;
        (&mut file)
            .take(HEAD_LIMIT as u64)
            .read_to_end(&mut bytes)
            .ok()?;
        bytes.truncate(
            bytes
                .iter()
                .rposition(|b| *b == b'\n')
                .map_or(0, |at| at + 1),
        );
        file.seek(SeekFrom::Start(
            metadata.len() - (TRANSCRIPT_LIMIT - HEAD_LIMIT) as u64,
        ))
        .ok()?;
        let mut tail = Vec::new();
        file.take((TRANSCRIPT_LIMIT - HEAD_LIMIT) as u64)
            .read_to_end(&mut tail)
            .ok()?;
        if let Some(start) = tail.iter().position(|b| *b == b'\n') {
            bytes.extend_from_slice(&tail[start + 1..]);
        }
    } else {
        file.take(TRANSCRIPT_LIMIT as u64)
            .read_to_end(&mut bytes)
            .ok()?;
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn find_transcript(
    root: &Path,
    session: &str,
    depth: usize,
    budget: &mut usize,
    codex: bool,
) -> Option<PathBuf> {
    let entries = std::fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_file() && path.extension().is_some_and(|ext| ext == "jsonl") {
            if path.file_stem().and_then(|s| s.to_str()).is_some_and(|s| {
                s == session || (codex && (s.starts_with(session) || s.ends_with(session)))
            }) {
                return Some(path);
            }
        } else if kind.is_dir() && depth > 0 {
            if let Some(path) = find_transcript(&path, session, depth - 1, budget, codex) {
                return Some(path);
            }
        }
    }
    None
}

fn opencode_transcript(path: &Path, session: &str, context: &mut TranscriptContext) -> Result<()> {
    use rusqlite::{Connection, OpenFlags};
    use std::fmt::Write;
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let wal = PathBuf::from(format!("{}-wal", path.display()));
    let conn = if wal.metadata().is_ok_and(|m| m.len() > 0) {
        // Read the live WAL, but never create a sidecar in another application's directory.
        ensure!(
            PathBuf::from(format!("{}-shm", path.display())).exists(),
            "OpenCode WAL has no shared-memory sidecar"
        );
        Connection::open_with_flags(path, flags)?
    } else {
        let mut uri = String::from("file:");
        for byte in path.to_string_lossy().replace('\\', "/").bytes() {
            if byte.is_ascii_alphanumeric() || b"/:._-".contains(&byte) {
                uri.push(byte as char);
            } else {
                write!(uri, "%{byte:02X}")?;
            }
        }
        uri.push_str("?mode=ro&immutable=1");
        Connection::open_with_flags(uri, flags | OpenFlags::SQLITE_OPEN_URI)?
    };
    conn.busy_timeout(Duration::from_millis(25))?;
    let mut stmt = conn.prepare("SELECT id, substr(CAST(data AS BLOB), 1, 4096) FROM message WHERE session_id = ?1 ORDER BY time_created DESC, id DESC LIMIT 40")?;
    let messages = stmt
        .query_map([session], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut remaining =
        TRANSCRIPT_LIMIT.saturating_sub(messages.iter().map(|(_, raw)| raw.len()).sum());
    let mut read_part =
        conn.prepare("SELECT substr(CAST(data AS BLOB), 1, ?2) FROM part WHERE id = ?1")?;
    for (id, raw) in messages.into_iter().rev() {
        let Ok(mut message) = serde_json::from_slice::<serde_json::Value>(&raw) else {
            continue;
        };
        if !message.is_object() {
            continue;
        }
        // Fetch complete parts within the shared budget; a fixed JSON prefix is not a message.
        let mut parts =
            conn.prepare("SELECT id FROM part WHERE message_id = ?1 ORDER BY id LIMIT 64")?;
        let mut rows = parts.query([id])?;
        let mut content = Vec::new();
        while remaining > 0 {
            let Some(row) = rows.next()? else {
                break;
            };
            let id: String = row.get(0)?;
            let raw: Vec<u8> =
                read_part.query_row(rusqlite::params![id, remaining as i64], |row| row.get(0))?;
            remaining = remaining.saturating_sub(raw.len());
            if let Ok(part) = serde_json::from_slice::<serde_json::Value>(&raw) {
                content.push(part);
            }
        }
        message["content"] = serde_json::Value::Array(content);
        context.observe(&message);
        if remaining == 0 {
            break;
        }
    }
    Ok(())
}

async fn git_diff(cwd: &Path) -> Option<String> {
    use tokio::io::AsyncReadExt;
    let mut command = Command::new("git");
    command
        .args([
            "--no-pager",
            "-c",
            "core.fsmonitor=false",
            "diff",
            "--unified=2",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
        ])
        .current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    tokio::time::timeout(Duration::from_secs(2), async {
        let mut child = command.spawn().ok()?;
        let mut bytes = Vec::new();
        child
            .stdout
            .take()?
            .take(DIFF_LIMIT as u64)
            .read_to_end(&mut bytes)
            .await
            .ok()?;
        if bytes.len() == DIFF_LIMIT {
            child.kill().await.ok()?;
            // Drop a partial final line rather than leak a secret split by the byte limit.
            bytes.truncate(
                bytes
                    .iter()
                    .rposition(|b| *b == b'\n')
                    .map_or(0, |at| at + 1),
            );
        } else if !child.wait().await.ok()?.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&bytes).into_owned())
    })
    .await
    .ok()
    .flatten()
}

fn prune_packet_files(root: &Path, extension: &str, limit: usize) -> Result<()> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_type()?.is_file()
            && entry.path().extension().and_then(|e| e.to_str()) == Some(extension)
        {
            files.push((entry.metadata()?.modified()?, entry.path()));
        }
    }
    files.sort_unstable();
    let excess = files.len().saturating_sub(limit);
    for (_, path) in files.into_iter().take(excess) {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

async fn capture_launch_output(
    mut stream: impl tokio::io::AsyncRead + Unpin,
    output: Arc<Mutex<Vec<u8>>>,
) {
    use tokio::io::AsyncReadExt;
    let mut chunk = [0u8; 4096];
    while let Ok(count) = stream.read(&mut chunk).await {
        if count == 0 {
            break;
        }
        let mut bytes = output.lock().unwrap_or_else(|e| e.into_inner());
        let keep = count.min(4096usize.saturating_sub(bytes.len()));
        bytes.extend_from_slice(&chunk[..keep]); // Drain beyond the cap so the child never blocks on its pipes.
    }
}

fn launch_excerpt(output: &Mutex<Vec<u8>>) -> Option<String> {
    let bytes = output.lock().unwrap_or_else(|e| e.into_inner());
    let excerpt = String::from_utf8_lossy(&bytes)
        .trim()
        .chars()
        .take(4096)
        .collect::<String>();
    (!excerpt.is_empty()).then_some(excerpt)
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
    out.sort_unstable();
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spaces::tests::{TestState, TEST_ENV};

    #[tokio::test]
    async fn transcript_and_receipt_smoke() {
        let _env = TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let fixture = TestState::new();
        let state = &fixture.state;
        let repo = lian_core::data_dir().join("receipt-repo");
        private_dir(&repo).unwrap();
        for args in [&["init", "-q"][..], &["add", "config.txt"][..]] {
            std::fs::write(repo.join("config.txt"), "count=1\n").unwrap();
            assert!(std::process::Command::new("git")
                .args(args)
                .current_dir(&repo)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .status()
                .unwrap()
                .success());
        }
        std::fs::write(repo.join("config.txt"), "count=2\nTOKEN=abcdefgh12345678\n").unwrap();
        let transcript = lian_core::data_dir().join("receipt-session.jsonl");
        let records = [
            serde_json::json!({"type":"user","message":{"role":"user","content":"Ship the receipt.\nMust keep dependencies unchanged.\nDo not modify main.rs."}}),
            serde_json::json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"check","name":"Bash","input":{"command":"cargo check"}}]}}),
            serde_json::json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"check","is_error":false,"content":"Exit code: 0"}]}}),
            serde_json::json!({"type":"response_item","payload":{"type":"function_call","id":"item","call_id":"test","name":"exec_command","arguments":"{\"cmd\":\"cargo test\"}"}}),
            serde_json::json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"test","output":"Process exited with code 1\ntest result: FAILED"}}),
        ].into_iter().map(|v| v.to_string()).collect::<Vec<_>>().join("\n");
        std::fs::write(&transcript, &records).unwrap();
        let task: TaskItem = serde_json::from_value(serde_json::json!({
            "id":"claude-code:receipt", "node_id":state.node.node_id, "source_id":"claude-code",
            "kind":"agent.session", "title":"Generic agent title", "status":"idle", "severity":"info",
            "badge":"Idle", "summary":"", "updated_at":now_ms(),
            "payload":{"session_file":transcript,"cwd":repo}
        })).unwrap();
        state.upsert_task(task.clone());
        let mut capsule = state
            .context
            .distill_task(
                state,
                DistillContextRequest {
                    task_id: task.id.clone(),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(capsule.goal.starts_with("Ship the receipt."));
        assert_eq!(capsule.constraints.len(), 2);
        assert_eq!(capsule.rejected_paths.len(), 1);
        assert_eq!(capsule.test_verdicts.len(), 2);
        assert!(capsule.test_verdicts[1].contains("failed (exit 1)"));
        assert!(capsule
            .diff_hunks
            .concat()
            .contains("TOKEN=[REDACTED:secret]"));
        assert!(capsule.diff_hunks.iter().map(String::len).sum::<usize>() <= DIFF_LIMIT);
        assert!(serde_json::to_value(&capsule)
            .unwrap()
            .get("_lian_diff_redactions")
            .is_none());
        let path = capsules_dir().join(format!("{}.json", capsule.id));
        let saved = read_package_file(&path).unwrap();
        let loaded = ContextManager::new(&state.db.lock().unwrap()).unwrap();
        let receipt_req = CreateReceiptRequest {
            capsule_id: Some(capsule.id.clone()),
            anonymize_paths: false,
            ..Default::default()
        };
        let receipt = loaded
            .create_receipt(state, receipt_req.clone())
            .await
            .unwrap();
        assert_eq!(receipt.redactions_applied, 1);
        assert_eq!(receipt.redaction_categories, ["secret"]);
        assert!(receipt.content.contains(RECEIPT_REDACTIONS_NOTE));
        let mut legacy: serde_json::Value = serde_json::from_str(&saved).unwrap();
        legacy
            .as_object_mut()
            .unwrap()
            .remove("_lian_diff_redactions");
        write_secret_file(&path, &serde_json::to_vec(&legacy).unwrap()).unwrap();
        let receipt = loaded.create_receipt(state, receipt_req).await.unwrap();
        assert_eq!(receipt.redactions_applied, 0); // Literal masks are not historical provenance.
        assert!(receipt.redaction_categories.is_empty());
        write_secret_file(&path, saved.as_bytes()).unwrap();
        capsule.goal.push_str(" API_KEY={{SECRET_dsp49k4g}}");
        capsule.env.repo_root = Some("/home/alice/private-repo".into());
        state
            .context
            .capsules
            .insert(capsule.id.clone(), capsule.clone());
        for format in [
            ReceiptFormat::Markdown,
            ReceiptFormat::Pr,
            ReceiptFormat::Json,
        ] {
            let result = state
                .context
                .create_receipt(
                    state,
                    CreateReceiptRequest {
                        capsule_id: Some(capsule.id.clone()),
                        format,
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
            assert_eq!(result.redactions_applied, 3);
            assert_eq!(result.redaction_categories, ["home_path", "secret"]);
            assert!(
                !result.content.contains("{{SECRET_dsp49k4g}}")
                    && !result.content.contains("/home/alice/")
            );
            if format == ReceiptFormat::Pr {
                assert!(result
                    .content
                    .contains("<details><summary>Diff (redacted)</summary>"));
            }
            if format == ReceiptFormat::Json {
                assert!(serde_json::from_str::<serde_json::Value>(&result.content)
                    .unwrap()
                    .get("capsule")
                    .is_some());
            }
        }
        let result = state
            .context
            .create_receipt(
                state,
                CreateReceiptRequest {
                    capsule_id: Some(capsule.id.clone()),
                    include_diff: false,
                    anonymize_paths: false,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(result.redactions_applied, 1);
        assert!(
            result.content.contains("/home/alice/") && !result.content.contains("## Diff Hunks")
        );
        assert_eq!(state.context.get_capsule(&capsule.id).unwrap(), capsule); // Redaction never mutates storage.
        let huge = format!(
            "{}\n{}\n{}",
            records.lines().next().unwrap(),
            "x".repeat(TRANSCRIPT_LIMIT * 4),
            records
        );
        std::fs::write(&transcript, huge).unwrap();
        assert!(transcript_tail(&transcript).unwrap().len() <= TRANSCRIPT_LIMIT);
        assert!(transcript_context(&task)
            .goal
            .unwrap()
            .starts_with("Ship the receipt."));
        let path = lian_core::data_dir().join("opencode.db");
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE message(id TEXT, session_id TEXT, time_created INTEGER, data TEXT); CREATE TABLE part(id TEXT, message_id TEXT, data TEXT);
            INSERT INTO message VALUES('m1','session',1,'{\"role\":\"user\"}'); INSERT INTO message VALUES('m2','session',2,'{\"role\":\"assistant\"}');").unwrap();
        let prompt = serde_json::json!({"type":"text", "text":format!("Implement the SQLite receipt. Must stay local.\n{}", "x".repeat(6000))}).to_string();
        let tool = serde_json::json!({"type":"tool", "tool":"bash", "state":{"status":"failed", "input":{"command":"cargo test"}, "output":format!("{}\ntest result: FAILED", "x".repeat(6000))}}).to_string();
        assert!(prompt.len() > 4096 && tool.len() > 4096);
        for (id, message, data) in [("p1", "m1", prompt), ("p2", "m2", tool)] {
            conn.execute(
                "INSERT INTO part VALUES(?1, ?2, ?3)",
                rusqlite::params![id, message, data],
            )
            .unwrap();
        }
        drop(conn);
        let mut grounded = TranscriptContext::default();
        opencode_transcript(&path, "session", &mut grounded).unwrap();
        assert!(grounded
            .goal
            .unwrap()
            .starts_with("Implement the SQLite receipt."));
        assert_eq!(grounded.constraints.len(), 1);
        assert_eq!(grounded.rejected_paths.len(), 1);
        assert_eq!(grounded.test_verdicts.len(), 1);
        assert!(grounded.test_verdicts[0].contains("cargo test — failed"));
        assert!(!path.with_extension("db-wal").exists());
    }

    #[tokio::test]
    async fn handoffs_are_unique_private_bounded_and_report_fast_exit() {
        let _env = TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let fixture = TestState::new();
        let state = &fixture.state;
        let capsule = ContextCapsule {
            schema: LCP_SCHEMA_V1.into(),
            id: "cap_smoke".into(),
            goal: "Continue from verified context".into(),
            created_at: now_ms(),
            ..Default::default()
        };
        state
            .context
            .capsules
            .insert(capsule.id.clone(), capsule.clone());
        let request = HandoffRequest {
            capsule_id: Some(capsule.id.clone()),
            target_agent: "codex".into(),
            ..Default::default()
        };
        let (first, second) = tokio::join!(
            state.context.handoff(state, request.clone()),
            state.context.handoff(state, request.clone())
        );
        let (first, second) = (first.unwrap(), second.unwrap());
        assert_ne!(first.handoff_file, second.handoff_file);
        assert!(Path::new(&first.handoff_file).starts_with(lian_core::data_dir().join("handoffs")));
        assert!(!first.launched && !first.command.is_empty());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&first.handoff_file)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
            let bin = lian_core::data_dir().join("bin");
            private_dir(&bin).unwrap();
            let executable = bin.join("codex");
            std::fs::write(
                &executable,
                "#!/bin/sh\nprintf 'immediate startup failure' >&2\nexit 7\n",
            )
            .unwrap();
            std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
            let old_path = std::env::var_os("PATH").unwrap_or_default();
            let mut paths = vec![bin];
            paths.extend(std::env::split_paths(&old_path));
            std::env::set_var("PATH", std::env::join_paths(paths).unwrap());
            let response = state
                .context
                .handoff(
                    state,
                    HandoffRequest {
                        launch: true,
                        ..request.clone()
                    },
                )
                .await;
            std::env::set_var("PATH", old_path);
            let response = response.unwrap();
            assert!(!response.ok && !response.launched);
            assert_eq!(response.exit_code, Some(7));
            assert!(response
                .output_excerpt
                .as_deref()
                .unwrap()
                .contains("startup failure"));
        }
        for i in 0..205 {
            let capsule = ContextCapsule {
                id: format!("cap_{i:04}"),
                created_at: i,
                ..capsule.clone()
            };
            write_secret_file(
                &capsules_dir().join(format!("{}.json", capsule.id)),
                &serde_json::to_vec(&capsule).unwrap(),
            )
            .unwrap();
        }
        let loaded = ContextManager::new(&state.db.lock().unwrap()).unwrap();
        assert_eq!(loaded.capsules.len(), 200);
        assert_eq!(std::fs::read_dir(capsules_dir()).unwrap().count(), 200);
        for i in 0..505 {
            state
                .context
                .pin_note(
                    state,
                    PinContextRequest {
                        space_id: Some("smoke".into()),
                        kind: "fact".into(),
                        content: format!("Verified note {i}"),
                        ..Default::default()
                    },
                )
                .unwrap();
        }
        assert_eq!(state.context.memory.len(), 500);
        assert_eq!(
            state
                .db
                .lock()
                .unwrap()
                .load_space_memory(None)
                .unwrap()
                .len(),
            500
        );
    }
}
