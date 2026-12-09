use serde::{Deserialize, Serialize};

use crate::{CliMode, CliParser, SourceConfig, SourceKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginKind {
    DeclarativeCli,
    StdioRpc,
}

fn default_true() -> bool {
    true
}

fn default_version() -> String {
    "0.1.0".to_string()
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

/// Unified TOML manifest for both L1 Declarative CLI plugins and L2 stdio JSON-RPC plugins.
/// Backward compatible with existing `plugins/*.toml` files where `kind = "cli"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default)]
    pub description: Option<String>,
    /// Accepts `"cli"` / `"declarative_cli"` or `"stdio_rpc"` / `"rpc"`.
    #[serde(default = "default_kind_str")]
    pub kind: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_interval_ms")]
    pub interval_ms: u64,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default)]
    pub command: Vec<String>,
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

fn default_kind_str() -> String {
    "cli".to_string()
}

impl PluginManifest {
    pub fn plugin_kind(&self) -> PluginKind {
        match self.kind.trim().to_ascii_lowercase().as_str() {
            "stdio_rpc" | "rpc" | "stdio" => PluginKind::StdioRpc,
            _ => PluginKind::DeclarativeCli,
        }
    }

    pub fn effective_command(&self) -> &[String] {
        #[cfg(target_os = "windows")]
        if let Some(ref win) = self.command_windows {
            if !win.is_empty() {
                return win;
            }
        }
        &self.command
    }

    pub fn to_source_config(&self) -> SourceConfig {
        SourceConfig {
            id: self.id.clone(),
            name: self.name.clone(),
            kind: match self.plugin_kind() {
                PluginKind::StdioRpc => SourceKind::StdioRpc,
                PluginKind::DeclarativeCli => SourceKind::Cli,
            },
            enabled: self.enabled,
            interval_ms: self.interval_ms,
            timeout_ms: self.timeout_ms,
            command: self.command.clone(),
            command_windows: self.command_windows.clone(),
            mode: self.mode,
            parser: self.parser,
            cwd: self.cwd.clone(),
            tags: self.tags.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PluginInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub kind: PluginKind,
    pub enabled: bool,
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub command: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}
