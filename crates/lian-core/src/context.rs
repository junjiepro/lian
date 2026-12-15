use std::fmt::Write;

use serde::{Deserialize, Serialize};

pub const LCP_SCHEMA_V1: &str = "lian.lcp/v1";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ContextEnv {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_head: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub active_urls: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ContextCapsule {
    pub schema: String,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    pub origin_agent: String,
    pub origin_task_id: String,
    pub goal: String,
    #[serde(default)]
    pub verified_facts: Vec<String>,
    #[serde(default)]
    pub decisions: Vec<String>,
    #[serde(default)]
    pub changed_files: Vec<String>,
    #[serde(default)]
    pub artifact_ids: Vec<String>,
    #[serde(default)]
    pub open_questions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constraints: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rejected_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub test_verdicts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diff_hunks: Vec<String>,
    #[serde(default)]
    pub env: ContextEnv,
    pub created_at: i64,
}

impl ContextCapsule {
    /// A compact handoff projection, retaining grounded facts and omitting empty lists.
    pub fn to_markdown(&self) -> String {
        let mut markdown = format!(
            "# Lian Context Packet — {}\n\n**Origin agent:** {}\n**Origin task:** {}\n",
            self.id, self.origin_agent, self.origin_task_id
        );
        for (label, value) in [
            ("Space", &self.space_id),
            ("Repo", &self.env.repo_root),
            ("Branch", &self.env.git_branch),
            ("HEAD", &self.env.git_head),
        ] {
            if let Some(value) = value {
                writeln!(markdown, "**{label}:** {value}").unwrap();
            }
        }
        writeln!(markdown, "\n## Goal\n\n{}", self.goal.trim()).unwrap();
        for (title, items) in [
            ("Verified Facts", &self.verified_facts),
            ("Decisions", &self.decisions),
            ("Changed Files", &self.changed_files),
            ("Linked Artifacts", &self.artifact_ids),
            ("Open Questions", &self.open_questions),
            ("Active URLs", &self.env.active_urls),
            ("Constraints", &self.constraints),
            ("Rejected Paths", &self.rejected_paths),
            ("Test Verdicts", &self.test_verdicts),
        ] {
            append_markdown_list(&mut markdown, title, items);
        }
        if self.diff_hunks.iter().any(|hunk| !hunk.trim().is_empty()) {
            markdown.push_str("\n## Diff Hunks\n\n```diff\n");
            for hunk in self
                .diff_hunks
                .iter()
                .filter(|hunk| !hunk.trim().is_empty())
            {
                markdown.push_str(hunk);
                if !hunk.ends_with('\n') {
                    markdown.push('\n');
                }
            }
            markdown.push_str("```\n");
        }
        markdown
    }
}

fn append_markdown_list(markdown: &mut String, title: &str, items: &[String]) {
    let mut items = items
        .iter()
        .map(|item| item.trim())
        .filter(|item| !item.is_empty())
        .peekable();
    if items.peek().is_none() {
        return;
    }
    writeln!(markdown, "\n## {title}\n").unwrap();
    for item in items {
        let mut lines = item.lines();
        writeln!(markdown, "- {}", lines.next().unwrap_or_default()).unwrap();
        for line in lines {
            writeln!(markdown, "  {line}").unwrap();
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SpaceMemoryNote {
    pub id: String,
    pub space_id: String,
    pub kind: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct FileClaim {
    pub id: String,
    pub space_id: String,
    pub agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub claimed_at: i64,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct DistillContextRequest {
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    #[serde(default)]
    pub verified_facts: Vec<String>,
    #[serde(default)]
    pub decisions: Vec<String>,
    #[serde(default)]
    pub open_questions: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptFormat {
    #[default]
    Markdown,
    Pr,
    Json,
}

impl ReceiptFormat {
    fn is_markdown(&self) -> bool {
        *self == Self::Markdown
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreateReceiptRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capsule_id: Option<String>,
    #[serde(default, skip_serializing_if = "ReceiptFormat::is_markdown")]
    pub format: ReceiptFormat,
    #[serde(
        default = "receipt_default_true",
        skip_serializing_if = "receipt_is_true"
    )]
    pub include_diff: bool,
    #[serde(
        default = "receipt_default_true",
        skip_serializing_if = "receipt_is_true"
    )]
    pub anonymize_paths: bool,
}

impl Default for CreateReceiptRequest {
    fn default() -> Self {
        Self {
            task_id: None,
            capsule_id: None,
            format: ReceiptFormat::Markdown,
            include_diff: true,
            anonymize_paths: true,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReceiptResult {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub capsule_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub task_id: String,
    #[serde(default, skip_serializing_if = "ReceiptFormat::is_markdown")]
    pub format: ReceiptFormat,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub content: String,
    #[serde(default, skip_serializing_if = "receipt_count_is_zero")]
    pub redactions_applied: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redaction_categories: Vec<String>,
    #[serde(default, skip_serializing_if = "receipt_time_is_zero")]
    pub created_at: i64,
}

fn receipt_default_true() -> bool {
    true
}
fn receipt_is_true(value: &bool) -> bool {
    *value
}
fn receipt_count_is_zero(value: &usize) -> bool {
    *value == 0
}
fn receipt_time_is_zero(value: &i64) -> bool {
    *value == 0
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct HandoffRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capsule_id: Option<String>,
    pub target_agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default)]
    pub launch: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct HandoffResult {
    pub ok: bool,
    pub capsule: ContextCapsule,
    pub target_agent: String,
    pub handoff_file: String,
    pub markdown: String,
    pub command: Vec<String>,
    pub command_display: String,
    pub launched: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_excerpt: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PinContextRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    #[serde(default = "default_fact_kind")]
    pub kind: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
}

fn default_fact_kind() -> String {
    "fact".into()
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ClaimFilesRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    pub agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_secs: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ClaimFilesResponse {
    pub ok: bool,
    pub claim: FileClaim,
    #[serde(default)]
    pub conflicts: Vec<FileClaim>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SpaceContextSnapshot {
    pub space_id: String,
    #[serde(default)]
    pub notes: Vec<SpaceMemoryNote>,
    #[serde(default)]
    pub capsules: Vec<ContextCapsule>,
    #[serde(default)]
    pub file_claims: Vec<FileClaim>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_is_a_concise_handoff_with_metadata_and_grounded_sections() {
        let capsule = ContextCapsule {
            schema: LCP_SCHEMA_V1.into(),
            id: "cap_review".into(),
            space_id: Some("review-studio".into()),
            origin_agent: "codex".into(),
            origin_task_id: "task_review".into(),
            goal: " Ship the review contracts. ".into(),
            verified_facts: vec![
                "core/src/rpc.rs:190 defines WS frames.\nOld JSON must still deserialize.".into(),
            ],
            decisions: vec!["Keep core synchronous.".into()],
            changed_files: vec!["core/src/space.rs".into()],
            artifact_ids: vec!["artifact_diff".into()],
            open_questions: vec!["Update downstream matches in Wave 2?".into()],
            env: ContextEnv {
                repo_root: Some("/workspace/lian".into()),
                git_branch: Some("feat/contracts".into()),
                git_head: Some("abc123".into()),
                active_urls: vec!["http://localhost:3000".into()],
            },
            created_at: 123,
            ..Default::default()
        };
        let markdown = capsule.to_markdown();
        assert!(markdown.starts_with("# Lian Context Packet — cap_review\n"));
        for text in [
            "**Origin agent:** codex",
            "**Origin task:** task_review",
            "**Space:** review-studio",
            "**Repo:** /workspace/lian",
            "**Branch:** feat/contracts",
            "**HEAD:** abc123",
            "## Goal\n\nShip the review contracts.",
            "## Verified Facts\n\n- core/src/rpc.rs:190 defines WS frames.\n  Old JSON must still deserialize.",
            "## Decisions\n\n- Keep core synchronous.",
            "## Changed Files\n\n- core/src/space.rs",
            "## Linked Artifacts\n\n- artifact_diff",
            "## Open Questions\n\n- Update downstream matches in Wave 2?",
            "## Active URLs\n\n- http://localhost:3000",
        ] {
            assert!(markdown.contains(text), "missing {text:?} in {markdown}");
        }
        assert!(markdown.ends_with('\n'));
        let json = serde_json::to_string(&capsule).unwrap();
        assert_eq!(
            serde_json::from_str::<ContextCapsule>(&json).unwrap(),
            capsule
        );

        let minimal: ContextCapsule = serde_json::from_str(
            r#"{
            "schema":"lian.lcp/v1", "id":"cap_minimal", "origin_agent":"codex",
            "origin_task_id":"task_review", "goal":"Review.", "created_at":123
        }"#,
        )
        .unwrap();
        assert_eq!(minimal.env, ContextEnv::default());
        assert!(!minimal.to_markdown().contains("## Verified Facts"));
        assert!(!minimal.to_markdown().contains("**Repo:**"));
        assert_eq!(minimal.to_markdown(), "# Lian Context Packet — cap_minimal\n\n**Origin agent:** codex\n**Origin task:** task_review\n\n## Goal\n\nReview.\n");
        let mut extended = minimal.clone();
        extended
            .constraints
            .push("Keep dependencies unchanged.".into());
        extended.rejected_paths.push("cargo test — exit 1".into());
        extended.test_verdicts.push("cargo check — exit 0".into());
        extended.diff_hunks.push("-old\n+new\n".into());
        for title in [
            "Constraints",
            "Rejected Paths",
            "Test Verdicts",
            "Diff Hunks",
        ] {
            assert!(extended.to_markdown().contains(&format!("## {title}\n")));
        }
        assert!(extended.to_markdown().contains("```diff\n-old\n+new\n```"));
        assert!(serde_json::to_value(&minimal)
            .unwrap()
            .get("constraints")
            .is_none());
        let receipt: CreateReceiptRequest = serde_json::from_str("{}").unwrap();
        assert_eq!(receipt, CreateReceiptRequest::default());
        assert!(receipt.include_diff && receipt.anonymize_paths);
        assert_eq!(serde_json::to_string(&receipt).unwrap(), "{}");
        let pin: PinContextRequest =
            serde_json::from_str(r#"{"content":"Keep core synchronous."}"#).unwrap();
        assert_eq!(pin.kind, "fact");
    }
}
