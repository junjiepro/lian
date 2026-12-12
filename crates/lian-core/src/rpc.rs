use serde::{Deserialize, Serialize};

use crate::{
    AgentTelemetry, ArtifactItem, ArtifactKind, BoardConfig, CloudStatus, ContextCapsule,
    DecisionPrompt, MetricKv, PeerConfig, PeerPermission, PluginInfo, SourceConfig, SpaceRecord,
    TaskAction, TaskItem, TaskSeverity, TaskStatus,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct DaemonInfo {
    pub node_id: String,
    pub hostname: String,
    pub host: String,
    pub port: u16,
    pub token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ipc_path: Option<String>,
    #[serde(default)]
    pub public_key: String,
    pub pid: u32,
    pub version: String,
    pub started_at: i64,
}

impl DaemonInfo {
    fn connection_host(&self) -> String {
        use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

        match self.host.trim_matches(['[', ']']).parse::<IpAddr>() {
            Ok(IpAddr::V4(address)) if address.is_unspecified() => Ipv4Addr::LOCALHOST.to_string(),
            Ok(IpAddr::V6(address)) => format!(
                "[{}]",
                if address.is_unspecified() {
                    Ipv6Addr::LOCALHOST
                } else {
                    address
                }
            ),
            _ => self.host.clone(),
        }
    }

    pub fn base_url(&self) -> String {
        format!("http://{}:{}", self.connection_host(), self.port)
    }

    pub fn ws_url(&self) -> String {
        format!(
            "ws://{}:{}/v1/ws?token={}",
            self.connection_host(),
            self.port,
            self.token
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct NodeInfo {
    pub node_id: String,
    pub hostname: String,
    pub os: String,
    pub arch: String,
    pub version: String,
    pub online: bool,
    #[serde(default)]
    pub is_local: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(default)]
    pub permission: PeerPermission,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct HealthResponse {
    pub ok: bool,
    pub node: NodeInfo,
    pub uptime_ms: i64,
    pub task_count: usize,
    pub waiting_count: usize,
    pub board_count: usize,
    pub source_count: usize,
    #[serde(default)]
    pub peer_count: usize,
    #[serde(default)]
    pub plugin_count: usize,
    #[serde(default)]
    pub cloud_connected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ActionResult {
    pub ok: bool,
    pub task_id: String,
    pub action_id: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct EmitTaskRequest {
    pub id: String,
    pub source_id: String,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default = "default_custom_kind")]
    pub kind: String,
    pub title: String,
    pub status: TaskStatus,
    #[serde(default)]
    pub severity: Option<TaskSeverity>,
    #[serde(default)]
    pub progress: Option<f32>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub badge: Option<String>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub metrics: Vec<MetricKv>,
    #[serde(default)]
    pub payload: serde_json::Value,
    #[serde(default)]
    pub raw: Option<String>,
    #[serde(default)]
    pub actions: Vec<TaskAction>,
    #[serde(default)]
    pub ttl_ms: Option<u64>,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PublishArtifactRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    pub kind: ArtifactKind,
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_capsule_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<TaskAction>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ArchiveArtifactRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ResolveDecisionRequest {
    pub option_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

fn default_custom_kind() -> String {
    "custom".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WsServerFrame {
    Snapshot {
        node: NodeInfo,
        #[serde(default)]
        nodes: Vec<NodeInfo>,
        tasks: Vec<TaskItem>,
        boards: Vec<BoardConfig>,
        sources: Vec<SourceConfig>,
        #[serde(default)]
        plugins: Vec<PluginInfo>,
        #[serde(default)]
        spaces: Vec<SpaceRecord>,
        #[serde(default)]
        peers: Vec<PeerConfig>,
        #[serde(default)]
        cloud: CloudStatus,
    },
    TaskUpsert {
        task: TaskItem,
    },
    TaskRemove {
        id: String,
    },
    BoardUpdated {
        board: BoardConfig,
    },
    SpaceUpdated {
        space: SpaceRecord,
    },
    SpaceRemoved {
        id: String,
    },
    CapsuleCreated {
        capsule: ContextCapsule,
    },
    SourceUpdated {
        source: SourceConfig,
    },
    PluginsUpdated {
        plugins: Vec<PluginInfo>,
    },
    NodesUpdated {
        nodes: Vec<NodeInfo>,
        peers: Vec<PeerConfig>,
    },
    CloudUpdated {
        cloud: CloudStatus,
    },
    ActionResult {
        result: ActionResult,
    },
    Pong {
        ts: i64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WsTier {
    Badge,
    Compact,
    #[default]
    Detail,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WsClientFrame {
    Auth {
        token: String,
    },
    Subscribe {
        tier: WsTier,
        #[serde(default)]
        space_id: Option<String>,
    },
    Ping {
        ts: i64,
    },
    TriggerRefresh {
        source_id: String,
    },
    DismissTask {
        task_id: String,
    },
    InvokeAction {
        task_id: String,
        action_id: String,
    },
    SaveBoard {
        board: BoardConfig,
    },
    SaveSource {
        source: SourceConfig,
    },
    TogglePlugin {
        plugin_id: String,
        enabled: bool,
    },
    AddPeer {
        peer: PeerConfig,
    },
    RemovePeer {
        peer_id: String,
    },
}
