use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Cli,
    StdioRpc,
    BuiltinSysinfo,
    ClaudeCode,
    Codex,
    Orca,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CliMode {
    Poll,
    Stream,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CliParser {
    Auto,
    Json,
    DockerInfo,
    Lines,
    Raw,
}

fn default_true() -> bool {
    true
}

fn default_interval_ms() -> u64 {
    10_000
}

fn default_timeout_ms() -> u64 {
    5_000
}

fn default_cli_mode() -> CliMode {
    CliMode::Poll
}

fn default_cli_parser() -> CliParser {
    CliParser::Auto
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SourceConfig {
    pub id: String,
    pub name: String,
    pub kind: SourceKind,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_interval_ms")]
    pub interval_ms: u64,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    /// For `SourceKind::Cli`: command + args (e.g. ["docker", "info", "--format", "json"]).
    #[serde(default)]
    pub command: Vec<String>,
    /// Optional Windows-specific command override.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_windows: Option<Vec<String>>,
    #[serde(default = "default_cli_mode")]
    pub mode: CliMode,
    #[serde(default = "default_cli_parser")]
    pub parser: CliParser,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

impl SourceConfig {
    pub fn effective_command(&self) -> &[String] {
        #[cfg(target_os = "windows")]
        if let Some(ref win) = self.command_windows {
            if !win.is_empty() {
                return win;
            }
        }
        &self.command
    }
}

pub fn default_sources() -> Vec<SourceConfig> {
    vec![
        SourceConfig {
            id: "orca".into(),
            name: "Orca".into(),
            kind: SourceKind::Orca,
            enabled: true,
            interval_ms: 3_000,
            timeout_ms: 2_000,
            command: vec![],
            command_windows: None,
            mode: CliMode::Poll,
            parser: CliParser::Auto,
            cwd: None,
            tags: vec!["agent".into(), "orca".into()],
        },
        SourceConfig {
            id: "claude-code".into(),
            name: "Claude Code".into(),
            kind: SourceKind::ClaudeCode,
            enabled: true,
            interval_ms: 4_000,
            timeout_ms: 2_000,
            command: vec![],
            command_windows: None,
            mode: CliMode::Poll,
            parser: CliParser::Auto,
            cwd: None,
            tags: vec!["agent".into(), "claude".into()],
        },
        SourceConfig {
            id: "codex".into(),
            name: "Codex".into(),
            kind: SourceKind::Codex,
            enabled: true,
            interval_ms: 4_000,
            timeout_ms: 2_000,
            command: vec![],
            command_windows: None,
            mode: CliMode::Poll,
            parser: CliParser::Auto,
            cwd: None,
            tags: vec!["agent".into(), "codex".into()],
        },
        SourceConfig {
            id: "sysinfo".into(),
            name: "Host Top / Sysinfo".into(),
            kind: SourceKind::BuiltinSysinfo,
            enabled: true,
            interval_ms: 3_000,
            timeout_ms: 2_000,
            command: vec![],
            command_windows: None,
            mode: CliMode::Poll,
            parser: CliParser::Auto,
            cwd: None,
            tags: vec!["system".into(), "top".into()],
        },
        SourceConfig {
            id: "cli.docker-info".into(),
            name: "Docker Info".into(),
            kind: SourceKind::Cli,
            enabled: true,
            interval_ms: 15_000,
            timeout_ms: 4_000,
            command: vec![
                "docker".into(),
                "info".into(),
                "--format".into(),
                "{{json .}}".into(),
            ],
            command_windows: None,
            mode: CliMode::Poll,
            parser: CliParser::DockerInfo,
            cwd: None,
            tags: vec!["docker".into(), "infra".into()],
        },
    ]
}
