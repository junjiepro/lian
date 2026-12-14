use serde::{Deserialize, Serialize};

use crate::{
    AgentTelemetry, ArtifactItem, DecisionPrompt, MetricKv, TaskAction, TaskItem, TaskSeverity,
    TaskStatus,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebMode {
    Local,
    Cloud,
}

/// Public runtime configuration returned by `GET /api/lian-config.json`
/// (and alias `GET /.well-known/lian-cloud.json`).
/// Security invariant: NEVER contains `service_role`, `sb_secret_*`, or DB credentials.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct LianWebConfig {
    pub version: String,
    pub mode: WebMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supabase_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supabase_anon_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daemon_http_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daemon_ws_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_locale: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_manifest_url: Option<String>,
}

/// Version & runtime metadata returned by `GET /v1/system/version`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SystemVersionInfo {
    pub version: String,
    pub os: String,
    pub arch: String,
    pub target_triple: String,
    pub web_bundle_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_dir: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct CloudStatus {
    pub enabled: bool,
    pub authenticated: bool,
    pub realtime_connected: bool,
    pub supabase_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud_web_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_sync_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default)]
    pub cloud_node_count: usize,
    #[serde(default)]
    pub include_raw: bool,
}

impl Default for CloudStatus {
    fn default() -> Self {
        Self {
            enabled: false,
            authenticated: false,
            realtime_connected: false,
            supabase_url: String::new(),
            cloud_web_url: None,
            user_id: None,
            email: None,
            last_sync_at: None,
            last_error: None,
            cloud_node_count: 0,
            include_raw: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct CloudAuthRequest {
    pub email: String,
    pub password: String,
    #[serde(default)]
    pub web_url: Option<String>,
    #[serde(default)]
    pub supabase_url: Option<String>,
    #[serde(default)]
    pub anon_key: Option<String>,
}

/// Persisted session stored locally in SQLite `meta` (never exposed over Mesh or cloud snapshots).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct CloudSession {
    pub supabase_url: String,
    pub anon_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud_web_url: Option<String>,
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: i64,
    pub user_id: String,
    pub email: String,
    #[serde(default)]
    pub include_raw: bool,
}

/// Stripped task representation safe for Supabase Control Plane + Realtime Broadcast.
/// `raw` output and the local task payload are strictly excluded.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct CloudTaskSummary {
    pub id: String,
    pub node_id: String,
    pub source_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    pub kind: String,
    pub title: String,
    pub status: TaskStatus,
    pub severity: TaskSeverity,
    pub badge: String,
    pub summary: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub metrics: Vec<MetricKv>,
    #[serde(default)]
    pub actions: Vec<TaskAction>,
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifacts: Vec<ArtifactItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<DecisionPrompt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telemetry: Option<AgentTelemetry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_capsule_id: Option<String>,
}

impl CloudTaskSummary {
    pub fn from_task(t: &TaskItem) -> Self {
        Self {
            id: t.id.clone(),
            node_id: t.node_id.clone(),
            source_id: t.source_id.clone(),
            parent_id: t.parent_id.clone(),
            kind: t.kind.clone(),
            title: t.title.clone(),
            status: t.status,
            severity: t.severity,
            badge: t.badge.clone(),
            summary: t.summary.clone(),
            tags: t.tags.clone(),
            metrics: t.metrics.clone(),
            actions: t.actions.clone(),
            updated_at: t.updated_at,
            space_id: t.space_id.clone(),
            artifacts: t.artifacts.clone(),
            decision: t.decision.clone(),
            telemetry: t.telemetry.clone(),
            context_capsule_id: t.context_capsule_id.clone(),
        }
    }

    pub fn into_task_item(self) -> TaskItem {
        TaskItem {
            id: self.id,
            node_id: self.node_id,
            source_id: self.source_id,
            parent_id: self.parent_id,
            kind: self.kind,
            title: self.title,
            status: self.status,
            severity: self.severity,
            progress: None,
            tags: self.tags,
            badge: self.badge,
            summary: self.summary,
            metrics: self.metrics,
            payload: serde_json::json!({ "via": "supabase_cloud" }),
            raw: None,
            actions: self.actions,
            started_at: None,
            updated_at: self.updated_at,
            ttl_ms: None,
            space_id: self.space_id,
            artifacts: self.artifacts,
            decision: self.decision,
            telemetry: self.telemetry,
            context_capsule_id: self.context_capsule_id,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cloud_summary_round_trips_outcomes_without_raw_or_payload() {
        let task: TaskItem = serde_json::from_value(json!({
            "id": "task", "node_id": "node", "source_id": "agent", "kind": "agent",
            "title": "Review", "status": "waiting_input", "severity": "attention",
            "badge": "waiting_input", "summary": "Ready for review", "updated_at": 10,
            "raw": "private stdout sentinel", "payload": {"stdout": "private payload sentinel"},
            "space_id": "demo", "context_capsule_id": "capsule",
            "artifacts": [{
                "id": "report", "task_id": "task", "space_id": "demo", "kind": "report_md",
                "title": "Report", "summary": "Two changes", "uri": "file:///report.md",
                "preview": {"lines": 2}, "archived": true, "created_at": 9,
                "context_capsule_id": "capsule",
                "actions": [{"id": "open", "label": "Open", "kind": "open"}]
            }],
            "decision": {"id": "decision:task", "question": "Proceed?", "evidence": "Reviewed",
                "options": [{"id": "approve", "label": "Approve", "primary": true}],
                "blocking_count": 1, "created_at": 8},
            "telemetry": {"model": "agent-model", "context_used_tokens": 1200,
                "cost_usd": 0.25, "cache_hit_ratio": 0.75, "current_tool": "review",
                "terminal_hint": {"pid": 42}}
        }))
        .unwrap();
        let encoded = serde_json::to_string(&CloudTaskSummary::from_task(&task)).unwrap();
        assert!(!encoded.contains("private stdout sentinel"));
        assert!(!encoded.contains("private payload sentinel"));
        let value: serde_json::Value = serde_json::from_str(&encoded).unwrap();
        assert!(value.get("raw").is_none() && value.get("payload").is_none());
        let restored = serde_json::from_str::<CloudTaskSummary>(&encoded)
            .unwrap()
            .into_task_item();
        assert_eq!(restored.space_id, task.space_id);
        assert_eq!(restored.artifacts, task.artifacts);
        assert_eq!(restored.decision, task.decision);
        assert_eq!(restored.telemetry, task.telemetry);
        assert_eq!(restored.context_capsule_id, task.context_capsule_id);
        assert!(restored.raw.is_none());
        assert_eq!(restored.payload, json!({"via": "supabase_cloud"}));
    }

    #[test]
    fn legacy_cloud_summary_defaults_and_omits_v2_fields() {
        let summary: CloudTaskSummary = serde_json::from_value(json!({
            "id": "task", "node_id": "node", "source_id": "agent", "kind": "agent",
            "title": "Legacy", "status": "idle", "severity": "info", "badge": "idle",
            "summary": "", "updated_at": 1, "raw": "must be ignored"
        }))
        .unwrap();
        let encoded = serde_json::to_value(&summary).unwrap();
        for field in [
            "space_id",
            "artifacts",
            "decision",
            "telemetry",
            "context_capsule_id",
            "raw",
        ] {
            assert!(encoded.get(field).is_none(), "{field} should be omitted");
        }
        let task = summary.into_task_item();
        assert!(
            task.space_id.is_none()
                && task.artifacts.is_empty()
                && task.decision.is_none()
                && task.telemetry.is_none()
                && task.context_capsule_id.is_none()
                && task.raw.is_none()
        );
    }
}
