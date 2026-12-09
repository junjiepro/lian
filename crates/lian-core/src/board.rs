use serde::{Deserialize, Serialize};

use crate::{TaskItem, TaskStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewLevel {
    Hidden,
    Badge,
    Compact,
    Detail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoardLayout {
    Grid,
    Columns,
    List,
    Hud,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct TaskSelector {
    #[serde(default)]
    pub node_ids: Vec<String>,
    #[serde(default)]
    pub source_ids: Vec<String>,
    #[serde(default)]
    pub kinds: Vec<String>,
    #[serde(default)]
    pub statuses: Vec<TaskStatus>,
    #[serde(default)]
    pub tags: Vec<String>,
}

impl TaskSelector {
    pub fn matches(&self, task: &TaskItem) -> bool {
        if !self.node_ids.is_empty()
            && !self.node_ids.iter().any(|n| n == "*" || n == &task.node_id)
        {
            return false;
        }
        if !self.source_ids.is_empty()
            && !self
                .source_ids
                .iter()
                .any(|s| s == "*" || s == &task.source_id || task.source_id.starts_with(s))
        {
            return false;
        }
        if !self.kinds.is_empty() && !self.kinds.iter().any(|k| k == "*" || k == &task.kind) {
            return false;
        }
        if !self.statuses.is_empty() && !self.statuses.contains(&task.status) {
            return false;
        }
        if !self.tags.is_empty() && !self.tags.iter().all(|tag| task.matches_tag(tag)) {
            return false;
        }
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct WidgetBinding {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_override: Option<String>,
    #[serde(default)]
    pub selector: TaskSelector,
    pub view_level: ViewLevel,
    #[serde(default = "default_renderer")]
    pub renderer: String,
    #[serde(default = "default_col_span")]
    pub col_span: u8,
    #[serde(default)]
    pub sort_order: i32,
}

fn default_renderer() -> String {
    "auto".to_string()
}

fn default_col_span() -> u8 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct BoardConfig {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub layout: BoardLayout,
    #[serde(default)]
    pub widgets: Vec<WidgetBinding>,
}

/// Built-in default boards demonstrating multi-granularity display (Req #5):
/// - `agents`: Focus on Claude Code, Codex, Orca (Docker hidden)
/// - `overview`: Agents in compact + System & Docker in compact/badge
/// - `infra`: System & Docker in full detail
pub fn default_boards() -> Vec<BoardConfig> {
    vec![
        BoardConfig {
            id: "agents".into(),
            name: "Agent Focus".into(),
            description: Some("Claude Code, Codex & Orca live sessions".into()),
            layout: BoardLayout::Grid,
            widgets: vec![
                WidgetBinding {
                    id: "w-orca".into(),
                    title_override: Some("Orca Sessions".into()),
                    selector: TaskSelector {
                        source_ids: vec!["orca".into()],
                        ..Default::default()
                    },
                    view_level: ViewLevel::Detail,
                    renderer: "agent-card".into(),
                    col_span: 2,
                    sort_order: 10,
                },
                WidgetBinding {
                    id: "w-claude".into(),
                    title_override: Some("Claude Code".into()),
                    selector: TaskSelector {
                        source_ids: vec!["claude-code".into()],
                        ..Default::default()
                    },
                    view_level: ViewLevel::Compact,
                    renderer: "agent-card".into(),
                    col_span: 2,
                    sort_order: 20,
                },
                WidgetBinding {
                    id: "w-codex".into(),
                    title_override: Some("Codex".into()),
                    selector: TaskSelector {
                        source_ids: vec!["codex".into()],
                        ..Default::default()
                    },
                    view_level: ViewLevel::Compact,
                    renderer: "agent-card".into(),
                    col_span: 2,
                    sort_order: 30,
                },
            ],
        },
        BoardConfig {
            id: "overview".into(),
            name: "Dev Overview".into(),
            description: Some("All active agents, host vitals & CLI tools in compact form".into()),
            layout: BoardLayout::Grid,
            widgets: vec![
                WidgetBinding {
                    id: "w-all-agents".into(),
                    title_override: Some("Coding Agents".into()),
                    selector: TaskSelector {
                        source_ids: vec!["orca".into(), "claude-code".into(), "codex".into()],
                        ..Default::default()
                    },
                    view_level: ViewLevel::Compact,
                    renderer: "agent-card".into(),
                    col_span: 2,
                    sort_order: 10,
                },
                WidgetBinding {
                    id: "w-sys-compact".into(),
                    title_override: Some("Host Vitals".into()),
                    selector: TaskSelector {
                        source_ids: vec!["sysinfo".into()],
                        ..Default::default()
                    },
                    view_level: ViewLevel::Compact,
                    renderer: "kv-grid".into(),
                    col_span: 1,
                    sort_order: 20,
                },
                WidgetBinding {
                    id: "w-docker-badge".into(),
                    title_override: Some("Docker".into()),
                    selector: TaskSelector {
                        source_ids: vec!["cli.docker-info".into()],
                        ..Default::default()
                    },
                    view_level: ViewLevel::Badge,
                    renderer: "auto".into(),
                    col_span: 1,
                    sort_order: 30,
                },
                WidgetBinding {
                    id: "w-cli-other".into(),
                    title_override: Some("CLI & Custom Tasks".into()),
                    selector: TaskSelector {
                        kinds: vec!["cli.snapshot".into(), "custom".into()],
                        ..Default::default()
                    },
                    view_level: ViewLevel::Compact,
                    renderer: "auto".into(),
                    col_span: 2,
                    sort_order: 40,
                },
            ],
        },
        BoardConfig {
            id: "infra".into(),
            name: "Infra Detail".into(),
            description: Some("Full detailed metrics for host top/sysinfo & Docker CLI".into()),
            layout: BoardLayout::Grid,
            widgets: vec![
                WidgetBinding {
                    id: "w-sys-detail".into(),
                    title_override: Some("System Top & Resources".into()),
                    selector: TaskSelector {
                        source_ids: vec!["sysinfo".into()],
                        ..Default::default()
                    },
                    view_level: ViewLevel::Detail,
                    renderer: "table".into(),
                    col_span: 2,
                    sort_order: 10,
                },
                WidgetBinding {
                    id: "w-docker-detail".into(),
                    title_override: Some("Docker Engine Info".into()),
                    selector: TaskSelector {
                        source_ids: vec!["cli.docker-info".into()],
                        ..Default::default()
                    },
                    view_level: ViewLevel::Detail,
                    renderer: "kv-grid".into(),
                    col_span: 2,
                    sort_order: 20,
                },
            ],
        },
    ]
}
