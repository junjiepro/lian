use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::{ArtifactKind, TaskStatus};

pub const SPACE_SCHEMA_V1: &str = "lian.space/v1";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpaceAttentionMode {
    #[default]
    OutcomeFirst,
    DecisionsOnly,
    LiveTelemetry,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpaceLayoutPreset {
    #[default]
    ArtifactGallery,
    DecisionDesk,
    Bento,
    CompareBranches,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SpaceAttention {
    #[serde(default)]
    pub mode: SpaceAttentionMode,
    #[serde(default = "default_true")]
    pub quiet_while_running: bool,
    #[serde(default = "default_notify_on")]
    pub notify_on: Vec<String>,
}

impl Default for SpaceAttention {
    fn default() -> Self {
        Self {
            mode: SpaceAttentionMode::default(),
            quiet_while_running: default_true(),
            notify_on: default_notify_on(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SpacePermissions {
    #[serde(default)]
    pub observe: Vec<String>,
    #[serde(default)]
    pub git_read: bool,
    #[serde(default)]
    pub notify: bool,
    #[serde(default)]
    pub network: Vec<String>,
    #[serde(default)]
    pub exec: Vec<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SpaceSource {
    pub id: String,
    #[serde(default = "default_selector_kind")]
    pub kind: String,
    #[serde(default)]
    pub source_ids: Vec<String>,
    #[serde(default)]
    pub kinds: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub command: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parser: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SpaceExtractor {
    #[serde(default)]
    pub on_status: Vec<TaskStatus>,
    pub artifact_kind: ArtifactKind,
    pub title_template: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_template: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SpaceAction {
    pub id: String,
    pub label: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default)]
    pub command: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SpaceLayout {
    #[serde(default)]
    pub preset: SpaceLayoutPreset,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SpaceManifest {
    pub schema: String,
    pub id: String,
    pub name: String,
    pub tagline: String,
    pub version: String,
    #[serde(default = "default_icon")]
    pub icon: String,
    #[serde(default = "default_accent")]
    pub accent: String,
    #[serde(default = "default_author")]
    pub author: String,
    #[serde(default = "default_category")]
    pub category: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remixed_from: Option<String>,
    /// Bundled workflow packs are opt-in; older user manifests remain enabled.
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_path: Option<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub config: std::collections::BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub attention: SpaceAttention,
    #[serde(default)]
    pub permissions: SpacePermissions,
    #[serde(default)]
    pub sources: Vec<SpaceSource>,
    #[serde(default)]
    pub extractors: Vec<SpaceExtractor>,
    #[serde(default)]
    pub actions: Vec<SpaceAction>,
    #[serde(default)]
    pub layout: SpaceLayout,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RemixPromptEntry {
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RemixLineage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remixed_from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default)]
    pub prompt_history: Vec<RemixPromptEntry>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SpaceRecord {
    pub manifest: SpaceManifest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default)]
    pub builtin: bool,
    #[serde(default)]
    pub exec_approved: bool,
    #[serde(default)]
    pub approved_exec: Vec<Vec<String>>,
    #[serde(default)]
    pub pending_exec: Vec<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lineage: Option<RemixLineage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ExploreSpaceEntry {
    pub id: String,
    pub name: String,
    pub tagline: String,
    pub category: String,
    pub author: String,
    pub repo: String,
    #[serde(default)]
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_image: Option<String>,
    #[serde(default)]
    pub permissions_summary: String,
    #[serde(default)]
    pub requires_exec: bool,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub remix_count: u64,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub builtin: bool,
    #[serde(default)]
    pub installed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SpaceValidationReport {
    pub valid: bool,
    #[serde(default)]
    pub errors: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub requested_exec: Vec<Vec<String>>,
    #[serde(default)]
    pub new_exec: Vec<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ValidateSpaceRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toml: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<SpaceManifest>,
    #[serde(default)]
    pub baseline_exec: Vec<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RemixSpaceRequest {
    pub source_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_slug: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub approve_permissions: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AiRemixStage {
    pub step: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AiRemixRequest {
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_slug: Option<String>,
    #[serde(default)]
    pub approve_new_permissions: bool,
    /// Optional exact permission diff reviewed by the caller. When supplied, an AI retry
    /// cannot silently approve different commands. Omitted retains explicit CLI blanket consent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_exec: Option<Vec<Vec<String>>>,
    #[serde(default)]
    pub preview_only: bool,
    #[serde(default)]
    pub job_id: Option<String>,
    #[serde(default)]
    pub commit_draft_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AiRemixResponse {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<SpaceRecord>,
    #[serde(default)]
    pub stages: Vec<AiRemixStage>,
    pub validation: SpaceValidationReport,
    #[serde(default)]
    pub requires_permission_approval: bool,
    #[serde(default)]
    pub pending_exec: Vec<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_diff: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    #[serde(default)]
    pub rollback_available: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ApproveSpacePermissionsRequest {
    #[serde(default)]
    pub exec: Vec<Vec<String>>,
    #[serde(default)]
    pub approve_all: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ExecSpaceCommandRequest {
    pub command: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ExecSpaceCommandResult {
    pub ok: bool,
    #[serde(default)]
    pub blocked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub stdout: String,
    #[serde(default)]
    pub stderr: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SpaceExportBundle {
    pub id: String,
    pub toml: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub readme: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lineage: Option<RemixLineage>,
}

fn default_true() -> bool {
    true
}

fn default_notify_on() -> Vec<String> {
    vec!["artifact".into(), "decision".into(), "guardrail".into()]
}

fn default_selector_kind() -> String {
    "selector".into()
}

fn default_icon() -> String {
    "layers".into()
}

fn default_accent() -> String {
    "cobalt".into()
}

fn default_author() -> String {
    "local".into()
}

fn default_category() -> String {
    "coding".into()
}

/// A single, portable directory name, never a path or traversal component.
pub fn is_valid_space_slug(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.as_bytes()[0].is_ascii_alphanumeric()
        // Win32 device names remain reserved even when used as directory names.
        && !matches!(id, "con" | "prn" | "aux" | "nul" | "com1" | "com2" | "com3" | "com4" | "com5" | "com6" | "com7" | "com8" | "com9" | "lpt1" | "lpt2" | "lpt3" | "lpt4" | "lpt5" | "lpt6" | "lpt7" | "lpt8" | "lpt9")
        && id.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        })
}

fn exec_program_name(program: &str) -> String {
    // Recognize Windows paths even when a manifest is validated on Linux (and vice versa).
    program
        .trim()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        // Win32 normalizes trailing dots and spaces in executable filenames.
        .trim_end_matches(['.', ' '])
        .to_ascii_lowercase()
}

fn is_shell_program(program: &str) -> bool {
    let name = exec_program_name(program);
    matches!(
        name.strip_suffix(".exe").unwrap_or(&name),
        "sh" | "bash"
            | "zsh"
            | "dash"
            | "ash"
            | "fish"
            | "ksh"
            | "csh"
            | "tcsh"
            | "yash"
            | "rc"
            | "nu"
            | "elvish"
            | "xonsh"
            | "cmd"
            | "powershell"
            | "pwsh"
            | "env"
            | "busybox"
    )
}

/// Reject shell interpreters rather than attempting to sanitize interpolated shell text.
pub fn is_forbidden_shell_exec(argv: &[String]) -> bool {
    let Some(program) = argv.first() else {
        return true;
    };
    let name = exec_program_name(program);
    // Win32 runs batch files through cmd.exe even when Rust is given an argv array.
    // Deny dispatchers such as env/busybox outright, not just recognizable nested shells.
    name.is_empty()
        || is_shell_program(program)
        || name.ends_with(".cmd")
        || name.ends_with(".bat")
        || name.ends_with(".ps1")
}

/// Stable, deduplicated argv union used by validation and permission review.
pub fn collect_space_exec_commands(manifest: &SpaceManifest) -> Vec<Vec<String>> {
    let mut seen = HashSet::new();
    manifest
        .permissions
        .exec
        .iter()
        .chain(
            manifest
                .sources
                .iter()
                .filter(|source| source.kind == "cli" && !source.command.is_empty())
                .map(|source| &source.command),
        )
        .chain(
            manifest
                .actions
                .iter()
                .filter(|action| action.kind == "exec" && !action.command.is_empty())
                .map(|action| &action.command),
        )
        .filter(|command| seen.insert(*command))
        .cloned()
        .collect()
}

pub fn validate_space_manifest(
    manifest: &SpaceManifest,
    baseline_exec: &[Vec<String>],
) -> SpaceValidationReport {
    let mut errors = Vec::new();
    if manifest.schema != SPACE_SCHEMA_V1 {
        errors.push(format!("schema must be {SPACE_SCHEMA_V1:?}"));
    }
    if !is_valid_space_slug(&manifest.id) {
        errors.push("id must be a lowercase ASCII slug of 1–64 characters, starting with a letter or digit and containing only letters, digits, '-' or '_'".into());
    }
    if manifest.name.trim().is_empty() {
        errors.push("name must not be empty".into());
    }
    if !matches!(
        manifest.category.as_str(),
        "coding" | "ship" | "research" | "ops" | "personal"
    ) {
        errors.push("category must be coding, ship, research, ops or personal".into());
    }

    let declared_exec: HashSet<_> = manifest.permissions.exec.iter().collect();
    for (index, command) in manifest.permissions.exec.iter().enumerate() {
        if is_forbidden_shell_exec(command) {
            errors.push(format!(
                "permissions.exec[{index}] is empty or invokes a forbidden shell wrapper"
            ));
        }
    }
    for source in manifest
        .sources
        .iter()
        .filter(|source| source.kind == "cli")
    {
        if is_forbidden_shell_exec(&source.command) {
            errors.push(format!(
                "cli source {:?} command is empty or invokes a forbidden shell wrapper",
                source.id
            ));
        }
        if !declared_exec.contains(&source.command) {
            errors.push(format!(
                "cli source {:?} command is not listed in permissions.exec",
                source.id
            ));
        }
    }
    for action in manifest
        .actions
        .iter()
        .filter(|action| action.kind == "exec")
    {
        if is_forbidden_shell_exec(&action.command) {
            errors.push(format!(
                "exec action {:?} command is empty or invokes a forbidden shell wrapper",
                action.id
            ));
        }
        if !declared_exec.contains(&action.command) {
            errors.push(format!(
                "exec action {:?} command is not listed in permissions.exec",
                action.id
            ));
        }
    }

    let requested_exec = collect_space_exec_commands(manifest);
    let baseline: HashSet<_> = baseline_exec.iter().collect();
    let new_exec = requested_exec
        .iter()
        .filter(|command| !baseline.contains(*command))
        .cloned()
        .collect();
    SpaceValidationReport {
        valid: errors.is_empty(),
        errors,
        warnings: Vec::new(),
        requested_exec,
        new_exec,
    }
}

pub fn parse_and_validate_space_toml(
    toml_str: &str,
    baseline_exec: &[Vec<String>],
) -> (Option<SpaceManifest>, SpaceValidationReport) {
    match toml::from_str::<SpaceManifest>(toml_str) {
        Ok(manifest) => {
            let report = validate_space_manifest(&manifest, baseline_exec);
            (Some(manifest), report)
        }
        Err(error) => (
            None,
            SpaceValidationReport {
                valid: false,
                errors: vec![format!("invalid space TOML: {error}")],
                warnings: Vec::new(),
                requested_exec: Vec::new(),
                new_exec: Vec::new(),
            },
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIMAL_SPACE: &str = r#"
        schema = "lian.space/v1"
        id = "review-studio"
        name = "Review Studio"
        tagline = "Review agent outcomes."
        version = "1.0.0"
    "#;

    fn argv(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| (*part).into()).collect()
    }

    #[test]
    fn slugs_are_portable_and_cannot_traverse() {
        for id in ["review-studio", "0_ops", "a", &"a".repeat(64)] {
            assert!(is_valid_space_slug(id), "{id:?}");
        }
        for id in [
            "",
            ".",
            "..",
            "../ops",
            "a/b",
            "a\\b",
            "-ops",
            "_ops",
            "Ops",
            "a.b",
            "a b",
            "涟",
            "con",
            "nul",
            "com1",
            "lpt9",
            &"a".repeat(65),
        ] {
            assert!(!is_valid_space_slug(id), "{id:?}");
        }
    }

    #[test]
    fn shell_wrappers_are_rejected_on_both_platforms() {
        for parts in [
            vec![],
            vec![""],
            vec!["  "],
            vec!["sh", "-c", "echo unsafe"],
            vec!["./sh"],
            vec!["/usr/bin/bash"],
            vec!["env", "git", "status"],
            vec!["env", "printf", "%s", ""],
            vec!["./env"],
            vec!["busybox", "sh"],
            vec!["build.cmd"],
            vec![r"C:\tools\build.bat"],
            vec!["/bin/bash", "script.sh"],
            vec!["/usr/bin/zsh"],
            vec!["dash"],
            vec!["fish"],
            vec!["cmd", "/c", "echo unsafe"],
            vec![r"C:\Windows\System32\CMD.EXE", "/C", "echo unsafe"],
            vec![r"C:\Windows\System32\cmd.exe.", "/c", "echo unsafe"],
            vec!["powershell", "-Command", "Write-Output unsafe"],
            vec!["powershell.exe"],
            vec!["pwsh"],
            vec!["pwsh.exe"],
            vec!["/usr/bin/env", "PATH=/bin", "sh", "-c", "echo unsafe"],
            vec!["env", "-S", "bash -c 'echo unsafe'"],
            vec!["env", "--split-string=sh -c 'echo unsafe'"],
            vec!["env", "-vSsh -c 'echo unsafe'"],
            vec!["env", "-c", "echo unsafe"],
            vec!["env", "/c", "echo unsafe"],
            vec!["env", "-Command", "echo unsafe"],
        ] {
            assert!(is_forbidden_shell_exec(&argv(&parts)), "{parts:?}");
        }
        for parts in [
            vec!["git", "status", "-sb"],
            vec!["git", "-c", "color.ui=false", "status"],
            vec!["cc", "-c", "main.c"],
            vec!["printf", "%s", "a; $(not-a-shell)"],
        ] {
            assert!(!is_forbidden_shell_exec(&argv(&parts)), "{parts:?}");
        }
    }

    #[test]
    fn permission_diff_is_deduplicated_and_commands_require_explicit_grants() {
        let mut manifest: SpaceManifest = toml::from_str(MINIMAL_SPACE).unwrap();
        let status = argv(&["git", "status", "-sb"]);
        let diff = argv(&["git", "diff", "--stat"]);
        let new_command = argv(&["gh", "pr", "view"]);
        manifest.permissions.exec = vec![status.clone(), diff.clone(), status.clone()];
        manifest.sources.push(SpaceSource {
            id: "git-status".into(),
            kind: "cli".into(),
            command: status.clone(),
            source_ids: Vec::new(),
            kinds: Vec::new(),
            tags: Vec::new(),
            cwd: None,
            interval_ms: None,
            interval_secs: None,
            parser: None,
        });
        manifest.actions.push(SpaceAction {
            id: "git-diff".into(),
            label: "Read diff".into(),
            kind: "exec".into(),
            command: diff.clone(),
            target_agent: None,
            prompt: None,
            url: None,
        });
        let baseline = vec![status.clone()];
        let report = validate_space_manifest(&manifest, &baseline);
        assert!(report.valid, "{:?}", report.errors);
        assert_eq!(report.requested_exec, vec![status.clone(), diff.clone()]);
        assert_eq!(report.new_exec, vec![diff.clone()]);

        manifest.sources[0].command = new_command.clone();
        manifest.actions[0].command = new_command.clone();
        let report = validate_space_manifest(&manifest, &baseline);
        assert!(!report.valid);
        assert_eq!(report.errors.len(), 2);
        assert!(report
            .errors
            .iter()
            .all(|error| error.contains("not listed in permissions.exec")));
        assert_eq!(
            report.requested_exec,
            vec![status, diff.clone(), new_command.clone()]
        );
        assert_eq!(report.new_exec, vec![diff, new_command]);

        let shell = argv(&["sh", "-c", "echo unsafe"]);
        manifest.permissions.exec = vec![shell.clone()];
        manifest.sources[0].command = shell.clone();
        manifest.actions[0].command = shell;
        let report = validate_space_manifest(&manifest, &[]);
        assert!(!report.valid);
        assert_eq!(report.errors.len(), 3);
        assert!(report
            .errors
            .iter()
            .all(|error| error.contains("forbidden shell wrapper")));
    }

    #[test]
    fn toml_defaults_are_calm_and_default_deny_and_validation_reports_errors() {
        let (manifest, report) = parse_and_validate_space_toml(MINIMAL_SPACE, &[]);
        assert!(report.valid, "{:?}", report.errors);
        let mut manifest = manifest.unwrap();
        assert_eq!(manifest.icon, "layers");
        assert_eq!(manifest.accent, "cobalt");
        assert_eq!(manifest.author, "local");
        assert_eq!(manifest.category, "coding");
        assert_eq!(manifest.attention.mode, SpaceAttentionMode::OutcomeFirst);
        assert!(manifest.attention.quiet_while_running);
        assert_eq!(
            manifest.attention.notify_on,
            ["artifact", "decision", "guardrail"]
        );
        assert_eq!(manifest.permissions, SpacePermissions::default());
        assert_eq!(manifest.layout.preset, SpaceLayoutPreset::ArtifactGallery);
        let explicit_tables: SpaceManifest = toml::from_str(&format!(
            "{MINIMAL_SPACE}\n[attention]\n[permissions]\n[layout]\n[[sources]]\nid = 'agents'"
        ))
        .unwrap();
        assert_eq!(explicit_tables.attention, manifest.attention);
        assert_eq!(explicit_tables.sources[0].kind, "selector");
        let serialized = toml::to_string(&explicit_tables).unwrap();
        assert_eq!(
            toml::from_str::<SpaceManifest>(&serialized).unwrap(),
            explicit_tables
        );

        manifest.schema = "lian.space/v2".into();
        manifest.id = "../escape".into();
        manifest.name = " ".into();
        manifest.category = "unknown".into();
        let serialized = toml::to_string(&manifest).unwrap();
        let (parsed, report) = parse_and_validate_space_toml(&serialized, &[]);
        assert!(parsed.is_some());
        assert!(!report.valid);
        assert_eq!(report.errors.len(), 4);

        let (parsed, report) = parse_and_validate_space_toml("schema = [", &[]);
        assert!(parsed.is_none());
        assert!(!report.valid);
        assert_eq!(report.errors.len(), 1);
        assert!(report.requested_exec.is_empty());
        assert!(report.new_exec.is_empty());
    }
}
