use serde::{Deserialize, Serialize};

/// Security permission tier for a paired remote peer (RCE guardrail).
/// `Admin` is NEVER granted by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerPermission {
    /// View remote node status, tasks, and boards only.
    Read,
    /// Read + invoke whitelisted task actions (rerun, dismiss, mute, plugin_rpc).
    Action,
    /// Full admin including remote CLI source creation (explicit opt-in only).
    Admin,
}

impl Default for PeerPermission {
    fn default() -> Self {
        PeerPermission::Action
    }
}

impl PeerPermission {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "read" | "readonly" | "read_only" => PeerPermission::Read,
            "admin" => PeerPermission::Admin,
            _ => PeerPermission::Action,
        }
    }

    pub fn allows(&self, required: PeerPermission) -> bool {
        *self >= required
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerTransport {
    /// Direct TCP/WS over LAN or Tailscale.
    Direct,
    /// Managed `ssh -N -L` tunnel to remote machine's loopback `liand`.
    SshTunnel,
}

impl Default for PeerTransport {
    fn default() -> Self {
        PeerTransport::Direct
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PeerConfig {
    pub id: String,
    pub name: String,
    /// e.g. `ws://100.64.0.12:47291` or `http://192.168.1.20:47291`
    pub address: String,
    #[serde(default)]
    pub transport: PeerTransport,
    /// When `transport == SshTunnel`, e.g. `user@host` (optional `-p` via `ssh_port`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_remote_port: Option<u16>,
    /// Expected Ed25519 public key (base64) of the remote node (pinned on pair).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_key: Option<String>,
    /// Optional pairing code used during initial handshake.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair_code: Option<String>,
    /// Permission this peer grants or requests.
    #[serde(default)]
    pub permission: PeerPermission,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

/// Trusted inbound peer record stored in SQLite (authorizes incoming remote nodes).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct TrustedPeer {
    pub node_id: String,
    pub hostname: String,
    pub public_key: String,
    pub permission: PeerPermission,
    pub paired_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PairInfo {
    pub node_id: String,
    pub hostname: String,
    pub public_key: String,
    pub pair_code: String,
    pub listen_addr: String,
    pub pair_uri: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct DiscoveredPeer {
    pub node_id: String,
    pub hostname: String,
    pub os: String,
    pub address: String,
    pub public_key: String,
}

/// Frames exchanged on `/v1/peer/ws` between two `liand` nodes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PeerWireFrame {
    /// Server -> Client immediately upon connect: cryptographic challenge.
    Challenge {
        nonce: String,
        node_id: String,
        hostname: String,
        public_key: String,
    },
    /// Client -> Server: signed challenge + identity (+ optional pair_code for first pairing).
    Auth {
        node_id: String,
        hostname: String,
        public_key: String,
        signature: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pair_code: Option<String>,
    },
    /// Server -> Client: authentication outcome + granted permission tier.
    AuthResult {
        ok: bool,
        permission: PeerPermission,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Bidirectional live sync payload.
    Snapshot {
        node: crate::NodeInfo,
        tasks: Vec<crate::TaskItem>,
        boards: Vec<crate::BoardConfig>,
    },
    TaskUpsert {
        task: crate::TaskItem,
    },
    TaskRemove {
        id: String,
    },
    BoardUpdated {
        board: crate::BoardConfig,
    },
    /// Remote action forwarding (checked against PeerPermission).
    InvokeAction {
        request_id: String,
        task_id: String,
        action_id: String,
    },
    ActionResult {
        request_id: String,
        ok: bool,
        message: String,
    },
    TriggerRefresh {
        source_id: String,
    },
}
