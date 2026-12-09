use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Running,
    WaitingInput,
    Idle,
    Succeeded,
    Failed,
    Unknown,
}

impl TaskStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            TaskStatus::Running => "running",
            TaskStatus::WaitingInput => "waiting_input",
            TaskStatus::Idle => "idle",
            TaskStatus::Succeeded => "succeeded",
            TaskStatus::Failed => "failed",
            TaskStatus::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "running" | "active" | "working" | "open" => TaskStatus::Running,
            "waiting_input" | "waiting" | "awaiting_input" | "needs_input" | "attention" => {
                TaskStatus::WaitingInput
            }
            "idle" | "ready" | "paused" => TaskStatus::Idle,
            "succeeded" | "success" | "done" | "completed" | "ok" => TaskStatus::Succeeded,
            "failed" | "error" | "errored" | "crashed" => TaskStatus::Failed,
            _ => TaskStatus::Unknown,
        }
    }

    pub fn default_severity(&self) -> TaskSeverity {
        match self {
            TaskStatus::WaitingInput => TaskSeverity::Attention,
            TaskStatus::Failed => TaskSeverity::Critical,
            TaskStatus::Unknown => TaskSeverity::Warning,
            _ => TaskSeverity::Info,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskSeverity {
    Info,
    Attention,
    Warning,
    Critical,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct MetricKv {
    pub label: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct TaskAction {
    pub id: String,
    pub label: String,
    pub kind: String,
    #[serde(default)]
    pub danger: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct TaskItem {
    pub id: String,
    pub node_id: String,
    pub source_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    pub kind: String,
    pub title: String,
    pub status: TaskStatus,
    pub severity: TaskSeverity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<f32>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub badge: String,
    pub summary: String,
    #[serde(default)]
    pub metrics: Vec<MetricKv>,
    #[serde(default)]
    pub payload: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<String>,
    #[serde(default)]
    pub actions: Vec<TaskAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_ms: Option<u64>,
}

impl TaskItem {
    pub fn matches_tag(&self, tag: &str) -> bool {
        self.tags.iter().any(|t| t == tag)
    }
}
