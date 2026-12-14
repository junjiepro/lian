use super::passive::{self, PassiveCollector};
use crate::state::AppState;
use serde_json::Value;
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::SystemTime;

pub(super) fn collector() -> PassiveCollector {
    PassiveCollector::new("aider", passive::roots("AIDER_HOME", &[".aider"]))
}

pub(super) fn workspace_histories(state: &AppState) -> Vec<(PathBuf, Option<SystemTime>, u64)> {
    // Inspect only workspaces already known to Lian, never recursively crawl arbitrary repos.
    let mut workspaces = HashSet::new();
    let mut tasks: Vec<_> = state
        .tasks
        .iter()
        .filter(|task| task.node_id == state.node.node_id)
        .map(|task| {
            (
                task.updated_at,
                task.payload
                    .get("cwd")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .or_else(|| task.telemetry.as_ref().and_then(|t| t.cwd.clone())),
            )
        })
        .collect();
    tasks.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, cwd) in tasks.into_iter().take(128) {
        if let Some(cwd) = cwd.filter(|cwd| !cwd.is_empty()) {
            workspaces.insert(PathBuf::from(cwd));
        }
    }
    for source in state
        .sources
        .iter()
        .filter(|source| source.enabled)
        .take(128)
    {
        if let Some(cwd) = source.cwd.as_ref().filter(|cwd| !cwd.is_empty()) {
            workspaces.insert(PathBuf::from(cwd));
        }
    }
    for space in state
        .spaces
        .spaces
        .iter()
        .filter(|space| space.manifest.enabled)
        .take(128)
    {
        if let Some(cwd) = space
            .manifest
            .repo_path
            .as_ref()
            .filter(|cwd| !cwd.is_empty())
        {
            workspaces.insert(PathBuf::from(cwd));
        }
    }
    let mut files = HashSet::new();
    for workspace in workspaces {
        for dir in workspace.ancestors().take(32) {
            files.insert(dir.join(".aider.chat.history.md"));
            // .git can be a directory or a worktree's gitdir pointer file.
            if dir.join(".git").exists() {
                break;
            }
        }
    }
    files
        .into_iter()
        .filter_map(|path| {
            let meta = path.metadata().ok()?;
            meta.is_file()
                .then(|| (path, meta.modified().ok(), meta.len()))
        })
        .collect()
}

pub fn ingest_hook(state: &AppState, body: Value) {
    passive::ingest_hook(state, "aider", body);
}
