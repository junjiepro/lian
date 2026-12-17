mod daemon;
mod hook_fast;
mod mcp;
mod process_guard;
mod service;
mod ui;
mod uninstall;
mod upgrade;
#[cfg(any(windows, test))]
mod windows_shell;
mod wrap;
mod ws_client;

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use lian_core::{
    current_target_triple, daemon_info_path, parse_and_validate_space_toml, resolve_web_dir,
    ActionResult, AiRemixRequest, AiRemixResponse, ApproveSpacePermissionsRequest, BoardConfig,
    CliMode, CliParser, CloudAuthRequest, CloudStatus, ContextCapsule, CreateReceiptRequest,
    DaemonInfo, DiscoveredPeer, DistillContextRequest, EmitTaskRequest, ExploreSpaceEntry,
    HandoffRequest, HandoffResult, HealthResponse, MetricKv, NodeInfo, PairInfo, PeerConfig,
    PeerPermission, PeerTransport, PinContextRequest, PluginInfo, ReceiptFormat, ReceiptResult,
    RemixSpaceRequest, SourceConfig, SourceKind, SpaceExportBundle, SpaceMemoryNote, SpaceRecord,
    SpaceValidationReport, SystemVersionInfo, TaskItem, TaskStatus, TrustedPeer, DEFAULT_PORT,
};
use serde_json::{json, Value};

#[derive(Parser)]
#[command(
    name = "lian",
    version,
    about = "Lian (涟) — Local-first Task & Agent Status Hub CLI",
    after_help = "5-minute Quick Start:\n  1. lian daemon start        Start the background daemon now (no login required).\n  2. lian setup claude-code   Connect Claude Code hooks, or run `lian ui`.\n  3. Run your agent or command and let Lian observe its work.\n  4. lian status              See live tasks; use `--json` for automation.\n\nUse `lian daemon install` to register login autostart.\nCursor / OpenCode / Gemini CLI / Aider are passively observed; no `lian setup` needed."
)]
struct Cli {
    /// Override daemon base URL (default: from ~/.lian/daemon.json or http://127.0.0.1:47291)
    #[arg(long, global = true)]
    url: Option<String>,

    /// Override the local data directory (default: LIAN_DATA_DIR or ~/.lian)
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,

    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(clap::Args)]
#[group(skip)]
struct JsonArgs {
    #[arg(long)]
    json: bool,
}

#[derive(Subcommand)]
enum Cmd {
    #[command(hide = true)]
    ProcessWatch {
        #[arg(long)]
        pid: u32,
        #[arg(long)]
        start: u64,
        #[arg(long)]
        image: PathBuf,
        #[arg(long, default_value = "10")]
        timeout_secs: u64,
    },
    /// Show live task statuses (human table or --json for Agents)
    #[group(args = ["json", "waiting", "source", "board", "node"])]
    Status {
        #[command(flatten)]
        json: JsonArgs,
        #[arg(long)]
        waiting: bool,
        #[arg(long)]
        source: Option<String>,
        #[arg(long)]
        board: Option<String>,
        #[arg(long)]
        node: Option<String>,
    },
    /// Stream real-time task updates over WebSocket
    Watch {
        #[arg(long)]
        ndjson: bool,
        /// Exit when the connection closes instead of reconnecting automatically
        #[arg(long)]
        no_reconnect: bool,
    },
    /// Emit or update a custom task status (useful for scripts & AI agents)
    Emit {
        #[arg(long)]
        id: String,
        #[arg(long, default_value = "custom")]
        source: String,
        #[arg(long)]
        title: String,
        #[arg(long, default_value = "running")]
        status: String,
        #[arg(long, default_value = "")]
        summary: String,
        #[arg(long)]
        badge: Option<String>,
        #[arg(long = "metric")]
        metrics: Vec<String>,
        #[arg(long)]
        ttl_ms: Option<u64>,
    },
    /// Invoke a task action (rerun, focus, mute, dismiss, or L2 plugin RPC action)
    #[group(args = ["task_id", "action_id", "json"])]
    Action {
        task_id: String,
        action_id: String,
        #[command(flatten)]
        json: JsonArgs,
    },
    /// Fast hook receiver (fire-and-forget unless --wait is specified)
    Hook {
        /// Provider name: claude-code | codex | acp | orca | opencode | gemini | cursor | aider
        provider: String,
        /// Optional raw JSON payload argument (Codex notify passes JSON as argv[1])
        payload: Option<String>,
        /// Wait synchronously for a Claude Code permission decision; fall back to the terminal if offline
        #[arg(long)]
        wait: bool,
        /// Permission wait in seconds (clamped to 1..=115)
        #[arg(long, default_value_t = 110, requires = "wait")]
        timeout_secs: u64,
        /// Deliver plugin Hooks only after an explicit ownership handoff
        #[arg(long)]
        plugin_hooks: bool,
    },
    /// Wrap a command and auto-surface it as a Lian task & artifact if it runs >10s (or fails)
    Wrap {
        /// Surface running task after N seconds (default: 10, or LIAN_WRAP_THRESHOLD_SECS)
        #[arg(long)]
        threshold_secs: Option<u64>,
        /// Custom task title
        #[arg(long)]
        title: Option<String>,
        /// Optional Space ID to associate with the wrapped task
        #[arg(long)]
        space: Option<String>,
        /// Print a JSON execution summary after inherited child stdout
        #[arg(long)]
        json: bool,
        /// Write pure JSON to this file, separate from child stdout
        #[arg(long)]
        summary_file: Option<PathBuf>,
        /// Command and arguments to execute (after `--`)
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
    /// Inspect and configure local budget and context guardrails
    Guardrails {
        #[command(subcommand)]
        action: GuardrailsCmd,
    },
    /// Configure hooks or OTLP; Cursor, OpenCode, Gemini CLI and Aider need no setup
    #[command(
        after_help = "Cursor / OpenCode / Gemini CLI / Aider are passively observed and do not require `lian setup`."
    )]
    Setup {
        /// Provider: claude-code | codex | otlp
        provider: String,
        /// Print what would change without modifying config files
        #[arg(long)]
        dry_run: bool,
        /// Observe Claude Code permissions asynchronously instead of waiting for approval
        #[arg(long)]
        passive_permissions: bool,
        /// Hand ordinary Claude Code Hooks to the Inbox plugin, keeping native permissions direct
        #[arg(long, conflicts_with = "passive_permissions")]
        plugin_hooks: bool,
    },
    /// Preview or remove this verified installation, retaining all user data
    #[group(args = ["dry_run", "yes", "json"])]
    Uninstall {
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        yes: bool,
        #[command(flatten)]
        json: JsonArgs,
    },
    /// Register an explicit installer inventory
    #[command(hide = true)]
    InstallRecord {
        #[arg(long)]
        manifest: PathBuf,
    },
    /// Manage the local liand background daemon
    Daemon {
        #[command(subcommand)]
        action: DaemonCmd,
    },
    /// List or inspect configured Boards
    Board {
        #[command(subcommand)]
        action: BoardCmd,
    },
    /// Validate, export, discover, and remix outcome-first Spaces
    Space {
        #[command(subcommand)]
        action: SpaceCmd,
    },
    /// Distill LCP capsules and pin facts or decisions to Space memory
    Context {
        #[command(subcommand)]
        action: ContextCmd,
    },
    /// Hand off a task's context to another agent or the clipboard
    #[group(args = ["task_id", "to", "capsule", "prompt", "launch", "json"])]
    Handoff {
        task_id: String,
        #[arg(long, value_parser = ["codex", "claude-code", "opencode", "clipboard"])]
        to: String,
        #[arg(long)]
        capsule: Option<String>,
        #[arg(long)]
        prompt: Option<String>,
        #[arg(long)]
        launch: bool,
        #[command(flatten)]
        json: JsonArgs,
    },
    /// Export a shareable, redacted task or capsule receipt
    Receipt {
        #[arg(required_unless_present = "capsule")]
        task_id: Option<String>,
        /// Export an existing capsule instead of distilling a task
        #[arg(long)]
        capsule: Option<String>,
        #[arg(long, default_value = "markdown", value_parser = ["markdown", "pr", "json"])]
        format: String,
        /// Omit diff hunks from the receipt
        #[arg(long)]
        no_diff: bool,
        /// Keep home paths instead of anonymizing them
        #[arg(long)]
        keep_paths: bool,
        /// Write receipt content to this file
        #[arg(long)]
        out: Option<PathBuf>,
        /// Print the full receipt result as JSON, not just its content
        #[arg(long)]
        json: bool,
    },
    /// List, add, or trigger Sources
    Source {
        #[command(subcommand)]
        action: SourceCmd,
    },
    /// Manage L1 declarative and L2 stdio JSON-RPC plugins
    Plugin {
        #[command(subcommand)]
        action: PluginCmd,
    },
    /// Multi-machine Ed25519 Mesh node pairing, discovery, and remote boards
    Node {
        #[command(subcommand)]
        action: NodeCmd,
    },
    /// Optional Supabase Cloud Sync (Auth, Control Plane + Realtime Broadcast)
    Cloud {
        #[command(subcommand)]
        action: CloudCmd,
    },
    /// Open native desktop, --tui in this terminal, or --web in a browser
    Ui {
        /// Open the zero-login Local Web UI served by liand in the default browser
        #[arg(long, conflicts_with = "tui")]
        web: bool,
        /// Run the packaged TUI in the current terminal
        #[arg(long)]
        tui: bool,
        /// Print the app path or --web URL without launching anything
        #[arg(long)]
        no_open: bool,
    },
    /// Check for and install signed Lian daemon & CLI updates (Ed25519 + SHA-256 verified)
    Upgrade {
        /// Only check if a newer version is available without installing
        #[arg(long)]
        check: bool,
        /// Reapply the selected release when its version matches this CLI (never downgrade)
        #[arg(long, conflicts_with = "check")]
        reinstall: bool,
        /// Target release version tag (e.g. v0.2.0)
        #[arg(long)]
        version: Option<String>,
        /// GitHub repository `<owner>/<repo>` hosting releases (or LIAN_RELEASE_REPO)
        #[arg(long)]
        repo: Option<String>,
        /// Direct update manifest URL (or LIAN_UPDATE_MANIFEST_URL)
        #[arg(long)]
        manifest_url: Option<String>,
        /// Base64 Ed25519 public key to verify `<manifest_url>.sig` (or LIAN_UPDATE_PUBKEY)
        #[arg(long)]
        pubkey: Option<String>,
        /// Explicitly allow unsigned update manifests (development builds only)
        #[arg(long)]
        allow_unsigned: bool,
        /// Output machine-readable JSON
        #[arg(long)]
        json: bool,
    },
    /// Verify daemon health, hooks, plugins, Local Web bundle, and Cloud sync
    Doctor {
        /// Output machine-readable JSON diagnostics (ideal for AI Agents)
        #[arg(long)]
        json: bool,
    },
    /// Run a stdio MCP (Model Context Protocol) server exposing Lian tools to AI agents
    Mcp,
}

#[derive(Subcommand)]
enum GuardrailsCmd {
    /// Show daily cost, configured limits, and active alerts
    #[group(args = ["json"])]
    Status {
        #[command(flatten)]
        json: JsonArgs,
    },
    /// Update only the specified guardrail settings
    #[group(args = ["daily_cost_limit", "clear_cost_limit", "context_watermark", "compaction_threshold", "tool_bloat_ratio", "json"])]
    Config {
        /// Set the daily USD ceiling (zero is allowed)
        #[arg(long, conflicts_with = "clear_cost_limit")]
        daily_cost_limit: Option<f64>,
        /// Remove the daily USD ceiling
        #[arg(long)]
        clear_cost_limit: bool,
        /// Context usage ratio that triggers a handoff prompt (0.1..=0.99)
        #[arg(long)]
        context_watermark: Option<f32>,
        /// Compactions without progress that trigger an alert (1..=20)
        #[arg(long, value_parser = clap::value_parser!(u8).range(1..=20))]
        compaction_threshold: Option<u8>,
        /// Tool catalog ratio that triggers an alert (0.10..=0.95)
        #[arg(long, value_parser = parse_tool_bloat_ratio)]
        tool_bloat_ratio: Option<f32>,
        #[command(flatten)]
        json: JsonArgs,
    },
}

#[derive(Subcommand)]
enum DaemonCmd {
    /// Register login autostart with the per-user service manager (and start now)
    #[group(args = ["no_start", "json"])]
    Install {
        #[arg(long)]
        no_start: bool,
        #[command(flatten)]
        json: JsonArgs,
    },
    /// Stop liand and remove its login service (keep all data)
    #[group(args = ["json"])]
    Uninstall {
        #[command(flatten)]
        json: JsonArgs,
    },
    /// Start liand now; use `install` to register login autostart
    #[group(args = ["json"])]
    Start {
        #[command(flatten)]
        json: JsonArgs,
    },
    /// Stop liand now without removing its registered login service
    #[group(args = ["json"])]
    Stop {
        #[command(flatten)]
        json: JsonArgs,
    },
    /// Restart liand now, retaining data and registered login autostart
    #[group(args = ["json"])]
    Restart {
        #[command(flatten)]
        json: JsonArgs,
    },
    /// Check daemon health and the registered login service
    #[group(args = ["json"])]
    Status {
        #[command(flatten)]
        json: JsonArgs,
    },
    /// Read recent daemon logs, optionally following new entries
    Logs {
        #[arg(long, short = 'n', default_value_t = 100)]
        lines: usize,
        #[arg(long, short = 'f')]
        follow: bool,
    },
}

#[derive(Subcommand)]
enum BoardCmd {
    #[group(args = ["json"])]
    List {
        #[command(flatten)]
        json: JsonArgs,
    },
    #[group(args = ["id", "json"])]
    Show {
        id: String,
        #[command(flatten)]
        json: JsonArgs,
    },
}

#[derive(Subcommand)]
enum SpaceCmd {
    /// List installed Spaces and their execution approval status
    #[group(args = ["json"])]
    List {
        #[command(flatten)]
        json: JsonArgs,
    },
    /// Validate a Space directory or space.toml file offline
    #[group(args = ["path", "json"])]
    Validate {
        path: PathBuf,
        #[command(flatten)]
        json: JsonArgs,
    },
    /// Export a Space as TOML or a portable directory
    #[group(args = ["id", "out", "json"])]
    Export {
        id: String,
        #[arg(long)]
        out: Option<PathBuf>,
        #[command(flatten)]
        json: JsonArgs,
    },
    /// Approve all requested commands or selected explicit argv arrays
    #[group(args = ["id", "all", "exec", "json"])]
    Approve {
        id: String,
        /// Approve all requested commands (also the default without --exec)
        #[arg(long, conflicts_with = "exec")]
        all: bool,
        /// Approve one JSON argv array; repeat for multiple commands, e.g. --exec '["git","status","-sb"]'
        #[arg(long, value_parser = parse_exec_argv)]
        exec: Vec<Vec<String>>,
        #[command(flatten)]
        json: JsonArgs,
    },
    /// Search the cached Lian Explore catalog
    #[group(args = ["query", "category", "json"])]
    Explore {
        #[arg(long)]
        query: Option<String>,
        #[arg(long)]
        category: Option<String>,
        #[command(flatten)]
        json: JsonArgs,
    },
    /// Remix a Space with execution blocked until explicitly approved
    #[group(args = ["source_id", "slug", "name", "approve_permissions", "json"])]
    Remix {
        source_id: String,
        #[arg(long)]
        slug: Option<String>,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        approve_permissions: bool,
        #[command(flatten)]
        json: JsonArgs,
    },
    /// Remix a Space using an installed local agent
    #[group(args = ["id", "prompt", "agent", "slug", "approve_new_permissions", "json"])]
    AiRemix {
        id: String,
        prompt: String,
        #[arg(long)]
        agent: Option<String>,
        #[arg(long)]
        slug: Option<String>,
        #[arg(long)]
        approve_new_permissions: bool,
        #[command(flatten)]
        json: JsonArgs,
    },
}

#[derive(Subcommand)]
enum ContextCmd {
    /// Distill a task's grounded context into an LCP capsule
    #[group(args = ["task_id", "space", "goal", "fact", "decision", "question", "markdown", "json"])]
    Distill {
        task_id: String,
        #[arg(long)]
        space: Option<String>,
        #[arg(long)]
        goal: Option<String>,
        #[arg(long)]
        fact: Vec<String>,
        #[arg(long)]
        decision: Vec<String>,
        #[arg(long)]
        question: Vec<String>,
        #[arg(long, conflicts_with = "json")]
        markdown: bool,
        #[command(flatten)]
        json: JsonArgs,
    },
    /// Show a capsule's context or its Markdown handoff projection
    #[group(args = ["capsule_id", "markdown", "json"])]
    Show {
        capsule_id: String,
        #[arg(long, conflicts_with = "json")]
        markdown: bool,
        #[command(flatten)]
        json: JsonArgs,
    },
    /// List capsules, optionally filtered by Space or task
    #[group(args = ["space", "task", "json"])]
    List {
        #[arg(long)]
        space: Option<String>,
        #[arg(long)]
        task: Option<String>,
        #[command(flatten)]
        json: JsonArgs,
    },
    /// Pin a verified fact or decision to Space memory
    #[group(args = ["content", "space", "kind", "agent", "task", "json"])]
    Pin {
        content: String,
        #[arg(long)]
        space: Option<String>,
        #[arg(long, default_value = "fact", value_parser = ["fact", "decision"])]
        kind: String,
        #[arg(long)]
        agent: Option<String>,
        #[arg(long)]
        task: Option<String>,
        #[command(flatten)]
        json: JsonArgs,
    },
}

#[derive(Subcommand)]
enum SourceCmd {
    #[group(args = ["json"])]
    List {
        #[command(flatten)]
        json: JsonArgs,
    },
    Run {
        id: String,
    },
    /// Add a new CLI poll source (e.g. `lian source add --id git --name "Git Status" -- git status -sb`)
    Add {
        #[arg(long)]
        id: String,
        #[arg(long)]
        name: String,
        #[arg(long, default_value_t = 10000)]
        interval_ms: u64,
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
}

#[derive(Subcommand)]
enum PluginCmd {
    #[group(args = ["json"])]
    List {
        #[command(flatten)]
        json: JsonArgs,
    },
    Install {
        /// Path to a plugin TOML manifest
        path: PathBuf,
    },
    Enable {
        id: String,
    },
    Disable {
        id: String,
    },
    Remove {
        id: String,
    },
}

#[derive(Subcommand)]
enum NodeCmd {
    /// List local + connected remote nodes
    #[group(args = ["json"])]
    List {
        #[command(flatten)]
        json: JsonArgs,
    },
    /// Show this node's Ed25519 public key & pairing code for other machines to connect
    #[group(args = ["json"])]
    PairInfo {
        #[command(flatten)]
        json: JsonArgs,
    },
    /// Discover Lian daemons advertising on the local LAN (UDP 47292)
    #[group(args = ["json"])]
    Discover {
        #[command(flatten)]
        json: JsonArgs,
    },
    /// Add and connect to a remote peer over LAN/Tailscale WS or managed SSH tunnel
    Add {
        #[arg(long)]
        id: Option<String>,
        #[arg(long)]
        name: String,
        /// Direct URL or host:port (e.g. http://100.64.0.5:47291); optional with --ssh
        #[arg(long, visible_alias = "addr", default_value = "")]
        address: String,
        #[arg(long)]
        pair_code: Option<String>,
        #[arg(long)]
        pubkey: Option<String>,
        /// Optional SSH target (e.g. user@gpu-box) to tunnel 127.0.0.1:47291 over SSH
        #[arg(long, visible_alias = "ssh")]
        ssh_target: Option<String>,
        #[arg(long)]
        ssh_remote_port: Option<u16>,
    },
    /// Disconnect and remove a configured remote peer
    Remove { id: String },
    /// Inspect boards defined on a remote node (Remote Board Viewer)
    #[group(args = ["node", "json"])]
    Boards {
        node: String,
        #[command(flatten)]
        json: JsonArgs,
    },
    /// List inbound peers trusted by this daemon
    #[group(args = ["json"])]
    TrustList {
        #[command(flatten)]
        json: JsonArgs,
    },
    /// Update permission tier (`read` | `action` | `admin`) for a trusted inbound peer
    SetPerm { node_id: String, permission: String },
    /// Revoke trust for an inbound peer
    Revoke { node_id: String },
}

#[derive(Subcommand)]
enum CloudCmd {
    /// Show current Supabase Cloud Sync status
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Sign in to Supabase Cloud Sync (supports --web-url auto-discovery)
    Login {
        #[arg(long)]
        email: String,
        #[arg(long)]
        password: String,
        /// Lian Cloud Web URL for automatic config discovery (or set LIAN_CLOUD_WEB_URL)
        #[arg(long)]
        web_url: Option<String>,
        /// Supabase project URL (or set LIAN_SUPABASE_URL)
        #[arg(long)]
        supabase_url: Option<String>,
        /// Supabase publishable/anon key (or set LIAN_SUPABASE_ANON_KEY)
        #[arg(long)]
        anon_key: Option<String>,
    },
    /// Create a new account on Supabase Cloud Sync (supports --web-url auto-discovery)
    Signup {
        #[arg(long)]
        email: String,
        #[arg(long)]
        password: String,
        /// Lian Cloud Web URL for automatic config discovery (or set LIAN_CLOUD_WEB_URL)
        #[arg(long)]
        web_url: Option<String>,
        /// Supabase project URL (or set LIAN_SUPABASE_URL)
        #[arg(long)]
        supabase_url: Option<String>,
        /// Supabase publishable/anon key (or set LIAN_SUPABASE_ANON_KEY)
        #[arg(long)]
        anon_key: Option<String>,
    },
    /// Sign out and stop Supabase Cloud Sync
    Logout,
    /// Trigger an immediate Control Plane sync
    Sync,
}

fn main() -> std::process::ExitCode {
    if let Some(code) = hook_fast::try_run_fast() {
        return code;
    }
    match run_cli() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            if JSON_ERRORS.get().copied().unwrap_or(false) {
                eprintln!("{}", json!({"ok": false, "error": format!("{err:#}")}));
            } else {
                eprintln!("Error: {err:#}");
            }
            std::process::ExitCode::FAILURE
        }
    }
}

fn run_cli() -> Result<()> {
    let matches = Cli::command().get_matches();
    let as_json = std::iter::successors(Some(&matches), |args| {
        args.subcommand().map(|(_, subcommand)| subcommand)
    })
    .any(|args| args.try_get_one::<bool>("json").ok().flatten() == Some(&true));
    let _ = JSON_ERRORS.set(as_json);
    let cli = Cli::from_arg_matches(&matches)?;
    if let Cmd::Uninstall {
        dry_run,
        yes,
        json: JsonArgs { json },
    } = &cli.cmd
    {
        return uninstall::run(
            *dry_run,
            *yes,
            *json,
            cli.data_dir.as_deref(),
            cli.url.as_deref(),
        );
    }
    if let Cmd::InstallRecord { manifest } = &cli.cmd {
        return uninstall::install(manifest);
    }
    if let Cmd::ProcessWatch {
        pid,
        start,
        image,
        timeout_secs,
    } = &cli.cmd
    {
        return process_guard::command(*pid, *start, image, *timeout_secs);
    }
    // Plugin exec-form Hooks use hook_fast; unsupported complex forms fail open.
    if let Cmd::Hook {
        plugin_hooks: true,
        wait,
        ..
    } = &cli.cmd
    {
        if *wait {
            println!("{{}}");
        }
        return Ok(());
    }
    if let Some(path) = &cli.data_dir {
        anyhow::ensure!(!path.as_os_str().is_empty(), "--data-dir must not be empty");
        let absolute = std::path::absolute(path)?;
        // Set the inherited directory before Tokio creates its runtime.
        std::env::set_var("LIAN_DATA_DIR", absolute);
    }
    // Global options may defer hook parsing to Clap; permission waits still never start Tokio.
    if let Cmd::Hook {
        provider,
        payload,
        wait: true,
        timeout_secs,
        ..
    } = &cli.cmd
    {
        hook_fast::run_wait(
            cli.data_dir.clone(),
            provider,
            payload.as_ref().map(|payload| payload.as_bytes().to_vec()),
            *timeout_secs,
        );
        return Ok(());
    }
    if let Cmd::Setup {
        provider,
        dry_run,
        passive_permissions,
        plugin_hooks,
    } = &cli.cmd
    {
        // Claude/Codex setup never needs file-creating daemon discovery.
        let base_url = if provider == "otlp" {
            resolve_base_url(cli.url.clone())
        } else {
            String::new()
        };
        if provider == "otlp" {
            let _ = DAEMON_TARGET_URL.set(base_url.clone());
        }
        return cmd_setup(
            &base_url,
            provider,
            *dry_run,
            *passive_permissions,
            *plugin_hooks,
        );
    }
    if let Cmd::Upgrade {
        check,
        reinstall,
        version,
        repo,
        manifest_url,
        pubkey,
        allow_unsigned,
        json,
    } = &cli.cmd
    {
        if !check {
            let exe = std::fs::canonicalize(std::env::current_exe()?)?;
            uninstall::upgrade_scope(
                exe.parent().context("Missing CLI root")?,
                &lian_core::data_dir(),
            )?;
        }
        return run_async(Box::pin(upgrade::run_upgrade_with_policy(
            upgrade::UpgradeOpts {
                base_url: cli.url.clone().unwrap_or_default(),
                check_only: *check,
                reinstall: *reinstall,
                version: version.clone(),
                repo: repo.clone(),
                manifest_url: manifest_url.clone(),
                pubkey: pubkey.clone(),
                as_json: *json,
            },
            *allow_unsigned,
        )));
    }
    // Staging validation must work without daemon discovery or an async runtime.
    if let Cmd::Space {
        action:
            SpaceCmd::Validate {
                path,
                json: JsonArgs { json },
            },
    } = &cli.cmd
    {
        return cmd_space_validate(path, *json);
    }
    run_async(Box::pin(async_main(cli)))
}

#[cold]
#[inline(never)]
fn run_async(
    future: std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + '_>>,
) -> Result<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(future)
}

// All command transports (including MCP and UI launch) share one resolved target.
static DAEMON_TARGET_URL: OnceLock<String> = OnceLock::new();
static JSON_ERRORS: OnceLock<bool> = OnceLock::new();

async fn async_main(cli: Cli) -> Result<()> {
    let base_url = resolve_base_url(cli.url.clone());
    let _ = DAEMON_TARGET_URL.set(base_url.clone());
    command_future(&base_url, cli).await
}

#[cold]
#[inline(never)]
fn command_future(
    base_url: &str,
    cli: Cli,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + '_>> {
    match cli.cmd {
        Cmd::Status {
            json: JsonArgs { json: as_json },
            waiting,
            source,
            board,
            node,
        } => Box::pin(cmd_status(base_url, as_json, waiting, source, board, node)),
        Cmd::Watch {
            ndjson,
            no_reconnect,
        } => {
            Box::pin(
                async move { cmd_watch(base_url, cli.url.as_deref(), ndjson, no_reconnect).await },
            )
        }
        Cmd::Emit {
            id,
            source,
            title,
            status,
            summary,
            badge,
            metrics,
            ttl_ms,
        } => Box::pin(cmd_emit(
            base_url, id, source, title, status, summary, badge, metrics, ttl_ms,
        )),
        Cmd::Action {
            task_id,
            action_id,
            json: JsonArgs { json: as_json },
        } => Box::pin(async move { cmd_action(base_url, &task_id, &action_id, as_json).await }),
        Cmd::Hook {
            provider, payload, ..
        } => Box::pin(async move { cmd_hook(base_url, &provider, payload).await }),
        Cmd::Wrap {
            threshold_secs,
            title,
            space,
            json: as_json,
            summary_file,
            command,
        } => Box::pin(async move {
            let exit_code = wrap::run(
                base_url,
                threshold_secs,
                title,
                space,
                as_json,
                summary_file,
                command,
            )
            .await?;
            // ExitCode would truncate Windows process statuses to eight bits.
            std::process::exit(exit_code);
        }),
        Cmd::Guardrails { action } => Box::pin(cmd_guardrails(base_url, action)),
        Cmd::Setup { .. }
        | Cmd::Uninstall { .. }
        | Cmd::InstallRecord { .. }
        | Cmd::ProcessWatch { .. } => {
            unreachable!("synchronous lifecycle command")
        }
        Cmd::Daemon { action } => Box::pin(cmd_daemon(base_url, action)),
        Cmd::Board { action } => Box::pin(cmd_board(base_url, action)),
        Cmd::Space { action } => Box::pin(cmd_space(base_url, action)),
        Cmd::Context { action } => Box::pin(cmd_context(base_url, action)),
        Cmd::Handoff {
            task_id,
            to,
            capsule,
            prompt,
            launch,
            json: JsonArgs { json: as_json },
        } => {
            let request = HandoffRequest {
                task_id: Some(task_id),
                capsule_id: capsule,
                target_agent: to,
                prompt,
                launch,
            };
            Box::pin(cmd_handoff(base_url, request, as_json))
        }
        Cmd::Receipt {
            task_id,
            capsule,
            format,
            no_diff,
            keep_paths,
            out,
            json: as_json,
        } => {
            let request = CreateReceiptRequest {
                task_id,
                capsule_id: capsule,
                format: match format.as_str() {
                    "pr" => ReceiptFormat::Pr,
                    "json" => ReceiptFormat::Json,
                    _ => ReceiptFormat::Markdown,
                },
                include_diff: !no_diff,
                anonymize_paths: !keep_paths,
            };
            Box::pin(cmd_receipt(base_url, request, out, as_json))
        }
        Cmd::Source { action } => Box::pin(cmd_source(base_url, action)),
        Cmd::Plugin { action } => Box::pin(cmd_plugin(base_url, action)),
        Cmd::Node { action } => Box::pin(cmd_node(base_url, action)),
        Cmd::Cloud { action } => Box::pin(cmd_cloud(base_url, action)),
        Cmd::Ui { web, tui, no_open } => Box::pin(cmd_ui(base_url, web, tui, no_open)),
        Cmd::Upgrade { .. } => unreachable!("synchronous upgrade entry"),
        Cmd::Doctor { json: as_json } => Box::pin(cmd_doctor(base_url, as_json)),
        Cmd::Mcp => Box::pin(mcp::run_mcp_server(base_url)),
    }
}

fn load_daemon_info() -> Option<DaemonInfo> {
    let text = std::fs::read_to_string(daemon_info_path()).ok()?;
    serde_json::from_slice(text.as_bytes()).ok()
}

fn resolve_base_url(override_url: Option<String>) -> String {
    if let Some(u) = override_url {
        return u.trim_end_matches('/').to_string();
    }
    if let Some(info) = load_daemon_info() {
        return info.base_url();
    }
    format!("http://127.0.0.1:{DEFAULT_PORT}")
}

fn load_daemon_token() -> Option<String> {
    load_daemon_token_for(DAEMON_TARGET_URL.get().map(String::as_str))
}

fn load_daemon_token_for(target: Option<&str>) -> Option<String> {
    if let Ok(tok) = std::env::var("LIAN_TOKEN") {
        let trimmed = tok.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    load_daemon_info()
        .filter(|info| {
            target.map_or(true, |target| {
                reqwest::Url::parse(target)
                    .ok()
                    .zip(reqwest::Url::parse(&info.base_url()).ok())
                    .map(|(target, local)| target.origin() == local.origin())
                    .unwrap_or(false)
            })
        })
        .map(|info| info.token)
        .filter(|t| !t.trim().is_empty())
}

fn api_client(timeout_ms: u64) -> Result<reqwest::Client> {
    let mut headers = reqwest::header::HeaderMap::new();
    if let Some(token) = load_daemon_token() {
        if let Ok(val) = reqwest::header::HeaderValue::from_str(&format!("Bearer {token}")) {
            headers.insert(reqwest::header::AUTHORIZATION, val);
        }
    }
    Ok(reqwest::Client::builder()
        .no_proxy()
        .default_headers(headers)
        .timeout(Duration::from_millis(timeout_ms))
        .build()?)
}

/// Keep transport recovery guidance and daemon error bodies consistent across commands.
trait DaemonRequestExt {
    async fn send_daemon(self) -> Result<reqwest::Response>;
    async fn send_daemon_unchecked(self) -> Result<reqwest::Response>;
}

impl DaemonRequestExt for reqwest::RequestBuilder {
    async fn send_daemon_unchecked(self) -> Result<reqwest::Response> {
        self.send().await.map_err(|error| {
            let url = error
                .url()
                .map(ToString::to_string)
                .or_else(|| DAEMON_TARGET_URL.get().cloned())
                .unwrap_or_default();
            daemon_connection_error(&url, error.into())
        })
    }

    async fn send_daemon(self) -> Result<reqwest::Response> {
        let response = self.send_daemon_unchecked().await?;
        let status = response.status();
        if !status.is_success() {
            let body = response
                .text()
                .await
                .context("Failed to read daemon HTTP error body")?;
            anyhow::bail!("liand returned HTTP {status}: {body}");
        }
        Ok(response)
    }
}

fn is_loopback_url(url: &str) -> bool {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .is_some_and(|host| {
            host.eq_ignore_ascii_case("localhost")
                || host
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        })
}

fn concise_error(error: &anyhow::Error) -> String {
    // The innermost source usually contains the useful OS transport detail.
    error
        .chain()
        .last()
        .unwrap_or(error.as_ref())
        .to_string()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn daemon_connection_error(url: &str, error: anyhow::Error) -> anyhow::Error {
    let transport_failure = error.chain().any(|source| {
        source
            .downcast_ref::<reqwest::Error>()
            .is_some_and(|err| err.is_connect() || err.is_timeout())
            || source
                .downcast_ref::<tokio::time::error::Elapsed>()
                .is_some()
            || source.downcast_ref::<io::Error>().is_some_and(|err| {
                matches!(
                    err.kind(),
                    io::ErrorKind::ConnectionRefused
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::NotConnected
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::UnexpectedEof
                )
            })
    });
    if !transport_failure {
        return error;
    }
    let endpoint = url
        .split("/v1/")
        .next()
        .unwrap_or(url)
        .trim_end_matches('/');
    let detail = concise_error(&error);
    if is_loopback_url(endpoint) {
        anyhow::anyhow!("Lian's background daemon (liand) is not running at {endpoint}. Run `lian daemon start`, then retry. ({detail})")
    } else {
        anyhow::anyhow!("Cannot reach the remote Lian daemon at {endpoint}. Check the remote daemon, address, and network connection. ({detail})")
    }
}

async fn cmd_status(
    base_url: &str,
    as_json: bool,
    waiting: bool,
    source: Option<String>,
    board: Option<String>,
    node: Option<String>,
) -> Result<()> {
    let client = api_client(3000)?;
    let mut params = Vec::new();
    if waiting {
        params.push(("status", "waiting_input".to_string()));
    }
    if let Some(s) = source {
        params.push(("source", s));
    }
    if let Some(b) = board {
        params.push(("board", b));
    }
    if let Some(n) = node {
        params.push(("node", n));
    }

    let tasks: Vec<TaskItem> = client
        .get(format!("{base_url}/v1/tasks"))
        .query(&params)
        .send_daemon()
        .await
        .context("Failed to connect to liand (is `liand` running?)")?
        .json()
        .await?;

    if as_json {
        println!("{}", serde_json::to_string_pretty(&tasks)?);
        return Ok(());
    }

    if tasks.is_empty() {
        println!("No matching tasks.");
        return Ok(());
    }

    println!(
        "{:<14} {:<16} {:<30} {:<18} {}",
        "STATUS", "SOURCE", "TITLE", "BADGE", "SUMMARY"
    );
    println!("{}", "-".repeat(108));
    for t in &tasks {
        let indent = if t.parent_id.is_some() { "↳ " } else { "" };
        println!(
            "{:<14} {:<16} {:<30} {:<18} {}",
            status_glyph(t.status),
            truncate(&t.source_id, 15),
            truncate(&format!("{indent}{}", t.title), 29),
            truncate(&t.badge, 17),
            truncate(&t.summary, 48),
        );
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn allow_daemon_foreground(daemon_pid: u32) {
    if daemon_pid == 0 {
        return;
    }
    #[link(name = "user32")]
    extern "system" {
        fn AllowSetForegroundWindow(dwProcessId: u32) -> i32;
    }
    unsafe {
        let _ = AllowSetForegroundWindow(daemon_pid);
    }
}

async fn cmd_action(base_url: &str, task_id: &str, action_id: &str, as_json: bool) -> Result<()> {
    let client = api_client(6000)?;
    #[cfg(target_os = "windows")]
    if action_id == "focus" {
        if let Some(info) = load_daemon_info() {
            allow_daemon_foreground(info.pid);
        }
    }
    let resp = client
        .post(format!("{base_url}/v1/tasks/{task_id}/actions/{action_id}"))
        .send_daemon_unchecked()
        .await
        .context("Failed to call liand action endpoint")?;
    let res: ActionResult = resp.json().await?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&res)?);
    } else if res.ok {
        println!("✓ [{} -> {}] {}", res.task_id, res.action_id, res.message);
    } else {
        eprintln!("✕ [{} -> {}] {}", res.task_id, res.action_id, res.message);
    }
    if !res.ok {
        std::process::exit(1);
    }
    Ok(())
}

async fn cmd_watch(
    base_url: &str,
    override_url: Option<&str>,
    ndjson: bool,
    no_reconnect: bool,
) -> Result<()> {
    let mut stdout = io::stdout();
    let mut backoff = 1u64;
    let mut connected_before = false;
    let mut cancelled = Box::pin(tokio::signal::ctrl_c());
    loop {
        // Respect an explicit remote target; otherwise rediscover local port/token.
        let target = if connected_before {
            resolve_base_url(override_url.map(str::to_owned))
        } else {
            base_url.to_owned()
        };
        let ws_url = target
            .replacen("http://", "ws://", 1)
            .replacen("https://", "wss://", 1)
            + "/v1/ws";
        let token = load_daemon_token_for(Some(&target));
        let connection = tokio::select! {
            result = tokio::time::timeout(Duration::from_secs(3),
                ws_client::WsClient::connect(&ws_url, token.as_deref())) => {
                match result {
                    Ok(result) => result,
                    Err(error) => Err(error.into()),
                }
            }
            result = cancelled.as_mut() => { result?; return Ok(()); }
        };
        let disconnected = match connection {
            Ok(mut ws) => {
                if connected_before {
                    eprintln!("[watch] Reconnected to {target}");
                }
                connected_before = true;
                loop {
                    let next = tokio::select! {
                        result = ws.next_text() => result,
                        result = cancelled.as_mut() => { result?; return Ok(()); }
                    };
                    match next {
                        Ok(Some(text)) => {
                            // Reset after receiving data, not just a handshake (avoid flap loops).
                            backoff = 1;
                            if let Err(error) = write_watch_frame(&mut stdout, &text, ndjson)
                                .and_then(|_| stdout.flush())
                            {
                                if error.kind() == io::ErrorKind::BrokenPipe {
                                    return Ok(());
                                }
                                return Err(error.into());
                            }
                        }
                        Ok(None) => break anyhow::anyhow!("WebSocket closed"),
                        Err(error) => break error,
                    }
                }
            }
            Err(error) => {
                let error = daemon_connection_error(&target, error);
                // Fail fast on a cold start; resilience begins after the first connection.
                if !connected_before || no_reconnect {
                    return Err(error);
                }
                error
            }
        };
        if no_reconnect {
            eprintln!("[watch] Disconnected: {}", concise_error(&disconnected));
            return Ok(());
        }
        eprintln!(
            "[watch] Disconnected: {}. Retrying in {backoff}s.",
            concise_error(&disconnected)
        );
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(backoff)) => {}
            result = cancelled.as_mut() => { result?; return Ok(()); }
        }
        backoff = (backoff * 2).min(15);
    }
}

fn write_watch_frame(stdout: &mut impl Write, text: &str, ndjson: bool) -> io::Result<()> {
    if ndjson {
        return writeln!(stdout, "{text}");
    }
    let Ok(frame) = serde_json::from_str::<Value>(text) else {
        return Ok(());
    };
    let status =
        |task: &Value| status_glyph(TaskStatus::parse(task["status"].as_str().unwrap_or("idle")));
    match frame["type"].as_str().unwrap_or("") {
        "snapshot" => {
            let tasks = frame["tasks"].as_array();
            writeln!(
                stdout,
                "[snapshot] node={} cluster_nodes={} tasks={}",
                frame["node"]["hostname"].as_str().unwrap_or(""),
                frame["nodes"].as_array().map_or(0, Vec::len),
                tasks.map_or(0, Vec::len)
            )?;
            if let Some(tasks) = tasks {
                for task in tasks {
                    writeln!(
                        stdout,
                        "  {:<14} {:<26} {:<16} {}",
                        status(task),
                        truncate(task["title"].as_str().unwrap_or(""), 25),
                        truncate(task["badge"].as_str().unwrap_or(""), 15),
                        truncate(task["summary"].as_str().unwrap_or(""), 60)
                    )?;
                }
            }
        }
        "task_upsert" => {
            let task = &frame["task"];
            writeln!(
                stdout,
                "[update]   {:<14} {:<26} {:<16} {}",
                status(task),
                truncate(task["title"].as_str().unwrap_or(""), 25),
                truncate(task["badge"].as_str().unwrap_or(""), 15),
                truncate(task["summary"].as_str().unwrap_or(""), 60)
            )?;
        }
        "task_remove" => writeln!(stdout, "[removed]  {}", frame["id"].as_str().unwrap_or(""))?,
        "board_updated" => writeln!(
            stdout,
            "[board]    updated {}",
            frame["board"]["id"].as_str().unwrap_or("")
        )?,
        "space_updated" => {
            let space = &frame["space"];
            writeln!(
                stdout,
                "[space]    updated {} ({}) exec_approved={}",
                space["manifest"]["id"].as_str().unwrap_or(""),
                space["manifest"]["name"].as_str().unwrap_or(""),
                space["exec_approved"].as_bool().unwrap_or(false)
            )?;
        }
        "space_removed" => writeln!(
            stdout,
            "[space]    removed {}",
            frame["id"].as_str().unwrap_or("")
        )?,
        "capsule_created" => {
            let capsule = &frame["capsule"];
            writeln!(
                stdout,
                "[capsule]  created {} task={} agent={}",
                capsule["id"].as_str().unwrap_or(""),
                capsule["origin_task_id"].as_str().unwrap_or(""),
                capsule["origin_agent"].as_str().unwrap_or("")
            )?;
        }
        "source_updated" => writeln!(
            stdout,
            "[source]   updated {}",
            frame["source"]["id"].as_str().unwrap_or("")
        )?,
        "plugins_updated" => writeln!(
            stdout,
            "[plugins]  {} installed",
            frame["plugins"].as_array().map_or(0, Vec::len)
        )?,
        "nodes_updated" => writeln!(
            stdout,
            "[nodes]    {} active",
            frame["nodes"].as_array().map_or(0, Vec::len)
        )?,
        "cloud_updated" => {
            let cloud = &frame["cloud"];
            writeln!(
                stdout,
                "[cloud]    auth={} realtime={} nodes={}",
                cloud["authenticated"].as_bool().unwrap_or(false),
                cloud["realtime_connected"].as_bool().unwrap_or(false),
                cloud["cloud_node_count"].as_u64().unwrap_or(0)
            )?;
        }
        "action_result" => {
            let result = &frame["result"];
            writeln!(
                stdout,
                "[action]   {} -> {} (ok={}): {}",
                result["task_id"].as_str().unwrap_or(""),
                result["action_id"].as_str().unwrap_or(""),
                result["ok"].as_bool().unwrap_or(false),
                result["message"].as_str().unwrap_or("")
            )?;
        }
        _ => {}
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn cmd_emit(
    base_url: &str,
    id: String,
    source: String,
    title: String,
    status: String,
    summary: String,
    badge: Option<String>,
    metrics: Vec<String>,
    ttl_ms: Option<u64>,
) -> Result<()> {
    let parsed_metrics: Vec<MetricKv> = metrics
        .into_iter()
        .filter_map(|item| {
            let (k, v) = item.split_once('=')?;
            Some(MetricKv {
                label: k.trim().to_string(),
                value: v.trim().to_string(),
                unit: None,
                tone: None,
            })
        })
        .collect();

    let req = EmitTaskRequest {
        id,
        source_id: source,
        parent_id: None,
        kind: "custom".into(),
        title,
        status: TaskStatus::parse(&status),
        severity: None,
        progress: None,
        tags: vec!["cli-emit".into()],
        badge,
        summary,
        metrics: parsed_metrics,
        payload: json!({}),
        raw: None,
        actions: vec![],
        ttl_ms,
        space_id: None,
        artifacts: vec![],
        decision: None,
        telemetry: None,
        context_capsule_id: None,
    };

    let client = api_client(3000)?;
    let resp: TaskItem = client
        .post(format!("{base_url}/v1/tasks/emit"))
        .json(&req)
        .send_daemon()
        .await
        .context("Failed to emit task to liand")?
        .json()
        .await?;

    println!("{}", serde_json::to_string(&resp)?);
    Ok(())
}

/// Ultra-fast, non-blocking hook forwarder (<250ms budget, always exits 0 so coding agents never stall).
async fn cmd_hook(base_url: &str, provider: &str, arg_payload: Option<String>) -> Result<()> {
    let raw = if let Some(p) = arg_payload {
        p
    } else {
        let mut buf = String::new();
        let _ = std::io::stdin().read_to_string(&mut buf);
        buf
    };

    let body: Value = serde_json::from_str(raw.trim()).unwrap_or_else(|_| json!({ "raw": raw }));

    if let Ok(client) = api_client(250) {
        let _ = client
            .post(format!("{base_url}/v1/hooks/{provider}"))
            .json(&body)
            .send_daemon()
            .await;
    }
    Ok(())
}

fn hook_shell_quote(value: &str) -> String {
    #[cfg(windows)]
    return format!("'{}'", value.replace('\'', "''"));
    #[cfg(not(windows))]
    return format!("'{}'", value.replace('\'', "'\\''"));
}

fn hook_literal_argument(word: &str) -> Option<String> {
    if let Some(value) = word.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        #[cfg(windows)]
        let value = value.replace("''", "'");
        #[cfg(not(windows))]
        let value = value.replace("'\\''", "'");
        return (hook_shell_quote(&value) == word).then_some(value);
    }
    if let Some(value) = word.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        // Accept the old literal quoted path, never multiple words or expansion.
        return (!value.contains(['"', '$', '`'])).then(|| value.to_string());
    }
    (!word.is_empty()
        && !word.chars().any(char::is_whitespace)
        && !word.contains(['\'', '"', '$', '`', ';', '&', '|', '<', '>']))
    .then(|| word.to_string())
}

fn is_lian_claude_hook(command: &str) -> bool {
    let command = command
        .trim()
        .strip_suffix(" --wait --timeout-secs 115")
        .unwrap_or(command.trim());
    let Some(prefix) = command.strip_suffix(" hook claude-code") else {
        return false;
    };
    let prefix = prefix.strip_prefix("& ").unwrap_or(prefix);
    // Only migrate a literal executable plus our optional literal directory.
    let executable = hook_literal_argument(prefix).or_else(|| {
        prefix
            .match_indices(" --data-dir ")
            .find_map(|(offset, flag)| {
                hook_literal_argument(&prefix[offset + flag.len()..])?;
                hook_literal_argument(&prefix[..offset])
            })
    });
    executable
        .is_some_and(|path| matches!(path.rsplit(['/', '\\']).next(), Some("lian" | "lian.exe")))
}

/// Setup never treats unreadable, oversized or symlinked user files as empty configuration.
fn read_setup_config(path: &std::path::Path) -> Result<Option<String>> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            anyhow::ensure!(
                meta.is_file(),
                "Refusing symlink or non-file at {}",
                path.display()
            );
            anyhow::ensure!(
                meta.len() <= 2 * 1024 * 1024,
                "Configuration file is too large"
            );
            Ok(Some(std::fs::read_to_string(path)?))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn write_setup_config(path: &std::path::Path, previous: Option<&str>, next: &str) -> Result<()> {
    use std::hash::BuildHasher;
    use std::io::Write;
    if previous == Some(next) {
        return Ok(());
    }
    let parent = path
        .parent()
        .context("Configuration has no parent directory")?;
    std::fs::create_dir_all(parent)?;
    let random = std::collections::hash_map::RandomState::new().hash_one(std::process::id());
    let temp = parent.join(format!(".lian-setup-{random:016x}.tmp"));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temp)?;
    let result = (|| -> Result<()> {
        file.write_all(next.as_bytes())?;
        file.sync_all()?;
        drop(file);
        anyhow::ensure!(
            read_setup_config(path)?.as_deref() == previous,
            "Configuration changed during setup; retry without overwriting it"
        );
        std::fs::rename(&temp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

#[derive(serde::Deserialize)]
struct CodexConfig {
    notify: Option<toml::Spanned<Vec<String>>>,
}

fn parse_codex_config(raw: &str) -> Result<CodexConfig> {
    toml::from_str(raw)
        .map_err(|_| anyhow::anyhow!("Invalid Codex config TOML; leaving configuration unchanged"))
}

fn cmd_setup(
    base_url: &str,
    provider: &str,
    dry_run: bool,
    passive_permissions: bool,
    plugin_hooks: bool,
) -> Result<()> {
    anyhow::ensure!(
        !plugin_hooks || matches!(provider, "claude-code" | "claude"),
        "Plugin Hook ownership is only supported for Claude Code"
    );
    if provider == "otlp" {
        return cmd_setup_otlp(base_url);
    }
    let lian_bin = std::fs::canonicalize(std::env::current_exe()?)?;
    let lian_bin = lian_bin
        .to_str()
        .context("Hook CLI path must be valid UTF-8")?;
    let data_dir = uninstall::setup_data()?;
    let data_dir = data_dir
        .to_str()
        .context("Hook data directory must be valid UTF-8")?;

    match provider {
        "claude-code" | "claude" => {
            let settings_path = std::env::var_os("CLAUDE_CONFIG_DIR")
                .filter(|path| !path.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    dirs::home_dir()
                        .unwrap_or_else(|| PathBuf::from("."))
                        .join(".claude")
                })
                .join("settings.json");

            let previous = read_setup_config(&settings_path)?;
            let mut root: Value = match &previous {
                Some(text) => serde_json::from_str(text).context("Invalid Claude settings JSON")?,
                None => json!({}),
            };

            let hook_cmd = format!(
                "{}{} --data-dir {} hook claude-code",
                if cfg!(windows) { "& " } else { "" },
                hook_shell_quote(lian_bin),
                hook_shell_quote(data_dir),
            );
            if let Some(groups) = root
                .pointer("/hooks/PermissionRequest")
                .and_then(Value::as_array)
            {
                for hook in groups
                    .iter()
                    .filter_map(|group| group.get("hooks").and_then(Value::as_array))
                    .flatten()
                {
                    if let Some(command) = hook.get("command").and_then(Value::as_str) {
                        let base = command
                            .trim()
                            .strip_suffix(" --wait --timeout-secs 115")
                            .or_else(|| command.trim().strip_suffix(" --wait --timeout-secs 110"))
                            .unwrap_or(command.trim());
                        let native = command.contains("--wait")
                            && (is_lian_claude_hook(base)
                                || (command.contains("lian")
                                    && command.contains("hook claude-code")));
                        let exec_native =
                            hook.get("args")
                                .and_then(Value::as_array)
                                .is_some_and(|args| {
                                    args.iter().any(|arg| arg.as_str() == Some("--wait"))
                                        && args.windows(2).any(|pair| {
                                            pair[0].as_str() == Some("hook")
                                                && pair[1].as_str() == Some("claude-code")
                                        })
                                        && matches!(
                                            command.rsplit(['/', '\\']).next(),
                                            Some("lian" | "lian.exe")
                                        )
                                });
                        anyhow::ensure!((!native || base == hook_cmd) && !exec_native,
                            "Another or ambiguous Lian native permission Hook already exists; leaving configuration unchanged");
                    }
                }
            }
            let events = [
                "SessionStart",
                "UserPromptSubmit",
                "PreToolUse",
                "PostToolUse",
                "PostToolUseFailure",
                "PreCompact",
                "PostCompact",
                "PermissionRequest",
                "Notification",
                "Stop",
                "SessionEnd",
            ];

            let hooks = root
                .as_object_mut()
                .context("settings.json root is not an object")?
                .entry("hooks")
                .or_insert_with(|| json!({}));

            let hooks_obj = hooks
                .as_object_mut()
                .context("hooks field is not an object")?;

            let mut owned = serde_json::Map::new();
            for ev in events {
                let permission = ev == "PermissionRequest" && !passive_permissions;
                let arr = hooks_obj
                    .entry(ev)
                    .or_insert_with(|| json!([]))
                    .as_array_mut()
                    .context("hook event entry is not an array")?;
                for entry in arr.iter_mut() {
                    if let Some(existing) = entry.get_mut("hooks").and_then(Value::as_array_mut) {
                        existing.retain(|hook| {
                            !hook
                                .get("command")
                                .and_then(Value::as_str)
                                .is_some_and(|command| {
                                    let command = command
                                        .trim()
                                        .strip_suffix(" --wait --timeout-secs 115")
                                        .or_else(|| {
                                            command
                                                .trim()
                                                .strip_suffix(" --wait --timeout-secs 110")
                                        })
                                        .unwrap_or(command.trim());
                                    command == hook_cmd
                                })
                        });
                    }
                }
                arr.retain(|entry| {
                    !(entry.as_object().is_some_and(|entry| entry.len() == 1)
                        && entry
                            .get("hooks")
                            .and_then(Value::as_array)
                            .is_some_and(Vec::is_empty))
                });
                if plugin_hooks && ev != "PermissionRequest" {
                    continue;
                }
                let node = json!({
                    "type": "command",
                    "command": if permission { format!("{hook_cmd} --wait --timeout-secs 115") } else { hook_cmd.clone() },
                    "shell": if cfg!(windows) { "powershell" } else { "bash" },
                    "timeout": if permission { 120 } else { 3 },
                    "async": !permission
                });
                owned.insert(ev.to_string(), node.clone());
                arr.push(json!({"hooks":[node]}));
            }

            let pretty = serde_json::to_string_pretty(&root)?;
            if dry_run {
                println!(
                    "Would configure {} owned Hooks at {} (mode: {})",
                    owned.len(),
                    settings_path.display(),
                    if plugin_hooks { "plugin" } else { "direct" }
                );
            } else {
                write_setup_config(&settings_path, previous.as_deref(), &pretty)?;
                uninstall::record_hooks(&settings_path, Value::Object(owned), Some(plugin_hooks))?;
                println!("✓ Installed Lian hooks into {}", settings_path.display());
            }
            Ok(())
        }
        "codex" => {
            let cfg_home = std::env::var_os("CODEX_HOME")
                .filter(|path| !path.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    dirs::home_dir()
                        .unwrap_or_else(|| PathBuf::from("."))
                        .join(".codex")
                });
            let cfg_path = cfg_home.join("config.toml");
            let args = [lian_bin, "--data-dir", data_dir, "hook", "codex"];
            let notify_line = format!("notify = {}", serde_json::to_string(&args)?);
            if dry_run {
                println!("Would set in {}:\n{}", cfg_path.display(), notify_line);
                return Ok(());
            }
            let previous = read_setup_config(&cfg_path)?;
            let mut content = previous.clone().unwrap_or_default();
            let config = parse_codex_config(&content)?;
            if let Some(notify) = config.notify {
                let old_args = notify.get_ref();
                let owned = old_args.len() == args.len()
                    && old_args.iter().zip(args).all(|(old, new)| old == new);
                anyhow::ensure!(
                    owned,
                    "Codex already has a different notify hook in {}; leaving it unchanged",
                    cfg_path.display()
                );
                // Replace only the owned array, preserving multiline TOML and comments.
                content.replace_range(notify.span(), &serde_json::to_string(&args)?);
            } else {
                content.insert_str(0, &format!("{notify_line}\n"));
            }
            parse_codex_config(&content)?;
            write_setup_config(&cfg_path, previous.as_deref(), &content)?;
            uninstall::record_hooks(&cfg_path, json!(args), None)?;
            println!(
                "✓ Installed Lian Codex notify hook into {}",
                cfg_path.display()
            );
            Ok(())
        }
        other => {
            anyhow::bail!("Unsupported setup provider: {other} (use claude-code, codex, or otlp). Cursor / OpenCode / Gemini CLI / Aider are passively observed and do not require `lian setup`.")
        }
    }
}

fn cmd_setup_otlp(base_url: &str) -> Result<()> {
    let token = load_daemon_token()
        .context("No liand token found; start `liand` or set LIAN_TOKEN for the selected daemon")?;
    reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))
        .context("Invalid liand bearer token")?;
    // OTLP header values are percent-encoded, not shell-escaped bearer strings.
    let encoded_token: String = token
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect();
    // Generic HTTP exporters append /v1/traces and /v1/metrics. Signal-specific
    // endpoints bypass that suffix and select the JSON-only receiver explicitly.
    for (name, value) in [
        ("OTEL_EXPORTER_OTLP_PROTOCOL", "http/json".into()),
        ("OTEL_EXPORTER_OTLP_ENDPOINT", format!("{base_url}/v1/otlp")),
        (
            "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
            format!("{base_url}/v1/otlp/traces"),
        ),
        (
            "OTEL_EXPORTER_OTLP_METRICS_ENDPOINT",
            format!("{base_url}/v1/otlp/metrics"),
        ),
        (
            "OTEL_EXPORTER_OTLP_HEADERS",
            format!("Authorization=Bearer%20{encoded_token}"),
        ),
    ] {
        #[cfg(windows)]
        println!("$env:{name} = {}", hook_shell_quote(&value));
        #[cfg(not(windows))]
        println!("export {name}={}", hook_shell_quote(&value));
    }
    Ok(())
}

async fn cmd_receipt(
    base_url: &str,
    request: CreateReceiptRequest,
    out: Option<PathBuf>,
    as_json: bool,
) -> Result<()> {
    let result: ReceiptResult = api_client(15_000)?
        .post(format!("{base_url}/v1/receipts"))
        .json(&request)
        .send_daemon()
        .await
        .context("Failed to create liand receipt")?
        .json()
        .await?;
    if let Some(path) = &out {
        std::fs::write(path, &result.content)
            .with_context(|| format!("Failed to write receipt to {}", path.display()))?;
    }
    if as_json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else if let Some(path) = &out {
        println!(
            "Wrote receipt to {} ({} redactions)",
            path.display(),
            result.redactions_applied
        );
    } else {
        io::stdout().write_all(result.content.as_bytes())?;
    }
    Ok(())
}

fn parse_tool_bloat_ratio(value: &str) -> std::result::Result<f32, String> {
    let ratio = value.parse::<f32>().map_err(|error| error.to_string())?;
    if !ratio.is_finite() || !(0.10..=0.95).contains(&ratio) {
        return Err("--tool-bloat-ratio must be a finite ratio between 0.10 and 0.95".into());
    }
    Ok(ratio)
}

async fn cmd_guardrails(base_url: &str, action: GuardrailsCmd) -> Result<()> {
    let client = api_client(3_000)?;
    let (request, as_json) = match action {
        GuardrailsCmd::Status {
            json: JsonArgs { json },
        } => (client.get(format!("{base_url}/v1/guardrails/status")), json),
        GuardrailsCmd::Config {
            daily_cost_limit,
            clear_cost_limit,
            context_watermark,
            compaction_threshold,
            tool_bloat_ratio,
            json: JsonArgs { json },
        } => {
            let mut config = serde_json::Map::new();
            if let Some(limit) = daily_cost_limit {
                anyhow::ensure!(
                    limit.is_finite() && limit >= 0.0,
                    "--daily-cost-limit must be finite and non-negative"
                );
                config.insert("daily_cost_limit_usd".into(), json!(limit));
            } else if clear_cost_limit {
                config.insert("daily_cost_limit_usd".into(), Value::Null);
            }
            if let Some(ratio) = context_watermark {
                anyhow::ensure!(
                    ratio.is_finite() && (0.1..=0.99).contains(&ratio),
                    "--context-watermark must be a finite ratio between 0.1 and 0.99"
                );
                config.insert("context_watermark_ratio".into(), json!(ratio));
            }
            if let Some(threshold) = compaction_threshold {
                config.insert("compaction_churn_threshold".into(), json!(threshold));
            }
            if let Some(ratio) = tool_bloat_ratio {
                config.insert("tool_catalog_bloat_ratio".into(), json!(ratio));
            }
            (
                client
                    .put(format!("{base_url}/v1/guardrails/config"))
                    .json(&config),
                json,
            )
        }
    };
    let status: Value = request
        .send_daemon()
        .await
        .context("Failed to connect to liand guardrails")?
        .json()
        .await?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&status)?);
    } else {
        let cost = status["daily_cost_usd"].as_f64().unwrap_or_default();
        let limit = status["daily_cost_limit_usd"]
            .as_f64()
            .map(|limit| format!("${limit:.2}"))
            .unwrap_or_else(|| "not set".into());
        let watermark = status["context_watermark_ratio"].as_f64().unwrap_or(0.85);
        let alerts = status["active_alerts"].as_u64().unwrap_or_default();
        println!("Daily cost:        ${cost:.4}");
        println!("Daily cost limit:  {limit}");
        println!("Context watermark: {:.0}%", watermark * 100.0);
        println!("Active alerts:     {alerts}");
        let compaction = status["compaction_churn_threshold"].as_u64().unwrap_or(3);
        let tool_bloat = status["tool_catalog_bloat_ratio"].as_f64().unwrap_or(0.35);
        println!("Compaction threshold: {compaction}");
        println!("Tool catalog bloat:   {:.0}%", tool_bloat * 100.0);
    }
    Ok(())
}

async fn cmd_daemon(base_url: &str, action: DaemonCmd) -> Result<()> {
    let liand_bin = find_sibling_bin("liand").unwrap_or_else(|| PathBuf::from("liand"));
    let (result, as_json) = match action {
        DaemonCmd::Status {
            json: JsonArgs { json },
        } => {
            let status = service::status(base_url).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&status)?);
            } else {
                println!(
                    "liand {} at {base_url}",
                    if status.health_ok {
                        "is healthy"
                    } else if status.daemon_running {
                        "is running (health unavailable)"
                    } else {
                        "is not running"
                    }
                );
                println!(
                    "Service: {} · installed={} · active={}",
                    status.service_manager, status.installed, status.service_active
                );
                if let Some(reason) = &status.fallback_reason {
                    println!("Fallback: {reason}");
                }
                #[cfg(target_os = "linux")]
                println!(
                    "Linger: {}",
                    match status.linger {
                        Some(true) => "enabled",
                        Some(false) => "disabled",
                        None => "unknown",
                    }
                );
                if let Some(note) = &status.note {
                    println!("Note: {note}");
                }
                if let Some(path) = status.unit_path {
                    println!("Unit: {}", path.display());
                }
                if let Some(pid) = status.pid {
                    println!("PID: {pid}");
                }
                if let Some(version) = status.version {
                    println!("Version: {version}");
                }
            }
            return Ok(());
        }
        DaemonCmd::Logs { lines, follow } => return service::logs(lines, follow).await,
        DaemonCmd::Install {
            no_start,
            json: JsonArgs { json },
        } => (
            service::install(&liand_bin, &lian_core::data_dir(), !no_start).await,
            json,
        ),
        DaemonCmd::Uninstall {
            json: JsonArgs { json },
        } => (service::uninstall().await, json),
        DaemonCmd::Start {
            json: JsonArgs { json },
        } => (service::start(&liand_bin).await, json),
        DaemonCmd::Stop {
            json: JsonArgs { json },
        } => (service::stop(base_url).await, json),
        DaemonCmd::Restart {
            json: JsonArgs { json },
        } => (service::restart(&liand_bin, base_url).await, json),
    };
    let report = match result {
        Ok(report) => report,
        Err(error) => {
            return Err(error);
        }
    };
    if !as_json
        && std::env::var("LIAN_SMOKE_PROCESS_PROOF").as_deref() == Ok("1")
        && matches!(report.action, "start" | "restart")
    {
        let pid = report.status.pid.context(daemon::UncertainStartup)?;
        let (image, start) = process_guard::identity(pid)?.context(daemon::UncertainStartup)?;
        anyhow::ensure!(
            image == std::fs::canonicalize(&liand_bin)?,
            "Smoke daemon image mismatch; retain its state"
        );
        println!(
            "LIAN_PROCESS_PROOF {}",
            serde_json::json!({"pid":pid,"start":start.to_string(),"image":image})
        );
    }
    if as_json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "liand {}: installed={} · running={} · healthy={}",
            report.action,
            report.status.installed,
            report.status.daemon_running,
            report.status.health_ok
        );
        if let Some(pid) = report.status.pid {
            println!("PID: {pid}");
        }
        if let Some(path) = report.status.unit_path {
            println!("Unit: {}", path.display());
        }
        if let Some(note) = report.note {
            println!("Note: {note}");
        }
    }
    Ok(())
}

async fn cmd_board(base_url: &str, action: BoardCmd) -> Result<()> {
    let client = api_client(3000)?;
    match action {
        BoardCmd::List {
            json: JsonArgs { json: as_json },
        } => {
            let boards: Vec<BoardConfig> = client
                .get(format!("{base_url}/v1/boards"))
                .send_daemon()
                .await?
                .json()
                .await?;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&boards)?);
            } else {
                for b in boards {
                    println!(
                        "{:<12} {:<18} ({} widgets) — {}",
                        b.id,
                        b.name,
                        b.widgets.len(),
                        b.description.unwrap_or_default()
                    );
                }
            }
            Ok(())
        }
        BoardCmd::Show {
            id,
            json: JsonArgs { json: as_json },
        } => cmd_status(base_url, as_json, false, None, Some(id), None).await,
    }
}

fn parse_exec_argv(value: &str) -> std::result::Result<Vec<String>, String> {
    let command: Vec<String> = serde_json::from_slice(value.as_bytes())
        .map_err(|error| format!("--exec must be a JSON argv array: {error}"))?;
    if command
        .first()
        .is_none_or(|program| program.trim().is_empty())
    {
        return Err("--exec must include a non-empty program name".into());
    }
    Ok(command)
}

fn cmd_space_validate(path: &std::path::Path, as_json: bool) -> Result<()> {
    let manifest_path = if path.is_dir() {
        path.join("space.toml")
    } else {
        path.to_path_buf()
    };
    let toml = std::fs::read_to_string(&manifest_path)
        .with_context(|| format!("Failed to read Space manifest {}", manifest_path.display()))?;
    let (_, report) = parse_and_validate_space_toml(&toml, &[]);
    if as_json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print_space_validation(&report);
    }
    anyhow::ensure!(report.valid, "Space validation failed");
    Ok(())
}

fn print_space_validation(report: &SpaceValidationReport) {
    println!(
        "Validation: {}",
        if report.valid { "valid" } else { "invalid" }
    );
    for error in &report.errors {
        println!("  Error: {error}");
    }
    for warning in &report.warnings {
        println!("  Warning: {warning}");
    }
    for (label, commands) in [
        ("Requested exec", &report.requested_exec),
        ("New exec", &report.new_exec),
    ] {
        for command in commands {
            println!("  {label}: {command:?}");
        }
    }
}

fn print_spaces(spaces: &[SpaceRecord]) -> Result<()> {
    if spaces.is_empty() {
        println!("No Spaces installed.");
        return Ok(());
    }
    println!(
        "{:<24} {:<30} {:<12} {:<20} {}",
        "ID", "NAME", "CATEGORY", "PRESET", "EXEC APPROVAL"
    );
    println!("{}", "-".repeat(104));
    for space in spaces {
        let preset = serde_json::to_value(space.manifest.layout.preset)?;
        let approval = if space.exec_approved {
            "approved"
        } else if space.pending_exec.is_empty() && space.manifest.permissions.exec.is_empty() {
            "not required"
        } else {
            "pending"
        };
        println!(
            "{:<24} {:<30} {:<12} {:<20} {}",
            truncate(&space.manifest.id, 23),
            truncate(&space.manifest.name, 29),
            space.manifest.category,
            preset.as_str().unwrap_or("-"),
            approval
        );
    }
    Ok(())
}

async fn cmd_space(base_url: &str, action: SpaceCmd) -> Result<()> {
    let timeout_ms = if matches!(&action, SpaceCmd::AiRemix { .. }) {
        60_000
    } else {
        5_000
    };
    let client = api_client(timeout_ms)?;
    match action {
        SpaceCmd::List {
            json: JsonArgs { json: as_json },
        } => {
            let spaces: Vec<SpaceRecord> = client
                .get(format!("{base_url}/v1/spaces"))
                .send_daemon()
                .await?
                .json()
                .await?;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&spaces)?);
            } else {
                print_spaces(&spaces)?;
            }
        }
        SpaceCmd::Validate {
            path,
            json: JsonArgs { json: as_json },
        } => {
            return cmd_space_validate(&path, as_json);
        }
        SpaceCmd::Export {
            id,
            out,
            json: JsonArgs { json: as_json },
        } => {
            let bundle: SpaceExportBundle = client
                .get(format!("{base_url}/v1/spaces/{id}/export"))
                .send_daemon()
                .await?
                .json()
                .await?;
            if let Some(dir) = out {
                anyhow::ensure!(!dir.as_os_str().is_empty(), "--out must not be empty");
                std::fs::create_dir_all(&dir).with_context(|| {
                    format!("Failed to create export directory {}", dir.display())
                })?;
                std::fs::write(dir.join("space.toml"), &bundle.toml)?;
                if let Some(readme) = &bundle.readme {
                    std::fs::write(dir.join("README.md"), readme)?;
                }
                if let Some(lineage) = &bundle.lineage {
                    std::fs::write(
                        dir.join(".remix.json"),
                        serde_json::to_string_pretty(lineage)?,
                    )?;
                }
                if !as_json {
                    println!("Exported Space `{}` to {}", bundle.id, dir.display());
                }
            } else if !as_json {
                print!("{}", bundle.toml);
            }
            if as_json {
                println!("{}", serde_json::to_string_pretty(&bundle)?);
            }
        }
        SpaceCmd::Approve {
            id,
            all,
            exec,
            json: JsonArgs { json: as_json },
        } => {
            let request = ApproveSpacePermissionsRequest {
                approve_all: all || exec.is_empty(),
                exec,
            };
            let space: SpaceRecord = client
                .post(format!("{base_url}/v1/spaces/{id}/approve"))
                .json(&request)
                .send_daemon()
                .await?
                .json()
                .await?;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&space)?);
            } else {
                print_spaces(std::slice::from_ref(&space))?;
            }
        }
        SpaceCmd::Explore {
            query,
            category,
            json: JsonArgs { json: as_json },
        } => {
            let mut params = Vec::new();
            if let Some(query) = query {
                params.push(("q", query));
            }
            if let Some(category) = category {
                params.push(("category", category));
            }
            let entries: Vec<ExploreSpaceEntry> = client
                .get(format!("{base_url}/v1/explore"))
                .query(&params)
                .send_daemon()
                .await?
                .json()
                .await?;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&entries)?);
            } else if entries.is_empty() {
                println!("No matching Spaces in Explore.");
            } else {
                println!(
                    "{:<24} {:<30} {:<12} {}",
                    "ID", "NAME", "CATEGORY", "TAGLINE"
                );
                println!("{}", "-".repeat(100));
                for entry in entries {
                    println!(
                        "{:<24} {:<30} {:<12} {}",
                        truncate(&entry.id, 23),
                        truncate(&entry.name, 29),
                        entry.category,
                        entry.tagline
                    );
                }
            }
        }
        SpaceCmd::Remix {
            source_id,
            slug,
            name,
            approve_permissions,
            json: JsonArgs { json: as_json },
        } => {
            let request = RemixSpaceRequest {
                source_id,
                new_slug: slug,
                name,
                approve_permissions,
            };
            let space: SpaceRecord = client
                .post(format!("{base_url}/v1/spaces/remix"))
                .json(&request)
                .send_daemon()
                .await?
                .json()
                .await?;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&space)?);
            } else {
                print_spaces(std::slice::from_ref(&space))?;
            }
        }
        SpaceCmd::AiRemix {
            id,
            prompt,
            agent,
            slug,
            approve_new_permissions,
            json: JsonArgs { json: as_json },
        } => {
            let request = AiRemixRequest {
                prompt,
                agent,
                new_slug: slug,
                approve_new_permissions,
                approved_exec: None,
                preview_only: false,
                job_id: None,
                commit_draft_id: None,
            };
            let result: AiRemixResponse = client
                .post(format!("{base_url}/v1/spaces/{id}/ai-remix"))
                .json(&request)
                .send_daemon()
                .await?
                .json()
                .await?;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&result)?);
            } else {
                for stage in &result.stages {
                    println!(
                        "[{}] {}{}",
                        stage.status,
                        stage.step,
                        stage
                            .detail
                            .as_ref()
                            .map(|detail| format!(" — {detail}"))
                            .unwrap_or_default()
                    );
                }
                print_space_validation(&result.validation);
                if let Some(space) = &result.space {
                    print_spaces(std::slice::from_ref(space))?;
                }
                if result.requires_permission_approval {
                    println!("New execution permissions require explicit approval:");
                    for command in &result.pending_exec {
                        println!("  {command:?}");
                    }
                }
                if let Some(error) = &result.error {
                    println!("Error: {error}");
                }
            }
            anyhow::ensure!(result.ok, "AI remix did not complete");
        }
    }
    Ok(())
}

fn print_capsule(capsule: &ContextCapsule, markdown: bool, as_json: bool) -> Result<()> {
    if as_json {
        println!("{}", serde_json::to_string_pretty(capsule)?);
    } else if markdown {
        print!("{}", capsule.to_markdown());
    } else {
        println!("Capsule: {}", capsule.id);
        println!("Task:    {}", capsule.origin_task_id);
        println!("Agent:   {}", capsule.origin_agent);
        if let Some(space) = &capsule.space_id {
            println!("Space:   {space}");
        }
        println!("Goal:    {}", capsule.goal);
        for (label, items) in [
            ("Verified facts", &capsule.verified_facts),
            ("Decisions", &capsule.decisions),
            ("Changed files", &capsule.changed_files),
            ("Artifacts", &capsule.artifact_ids),
            ("Open questions", &capsule.open_questions),
        ] {
            if !items.is_empty() {
                println!("{label}:");
                for item in items {
                    println!("  - {item}");
                }
            }
        }
    }
    Ok(())
}

async fn cmd_context(base_url: &str, action: ContextCmd) -> Result<()> {
    let client = api_client(5_000)?;
    match action {
        ContextCmd::Distill {
            task_id,
            space,
            goal,
            fact,
            decision,
            question,
            markdown,
            json: JsonArgs { json: as_json },
        } => {
            let request = DistillContextRequest {
                task_id,
                space_id: space,
                goal,
                verified_facts: fact,
                decisions: decision,
                open_questions: question,
            };
            let capsule: ContextCapsule = client
                .post(format!("{base_url}/v1/context/distill"))
                .json(&request)
                .send_daemon()
                .await?
                .json()
                .await?;
            print_capsule(&capsule, markdown, as_json)?;
        }
        ContextCmd::Show {
            capsule_id,
            markdown,
            json: JsonArgs { json: as_json },
        } => {
            let capsule: ContextCapsule = client
                .get(format!("{base_url}/v1/context/capsules/{capsule_id}"))
                .send_daemon()
                .await?
                .json()
                .await?;
            print_capsule(&capsule, markdown, as_json)?;
        }
        ContextCmd::List {
            space,
            task,
            json: JsonArgs { json: as_json },
        } => {
            let mut params = Vec::new();
            if let Some(space) = space {
                params.push(("space_id", space));
            }
            if let Some(task) = task {
                params.push(("task_id", task));
            }
            let capsules: Vec<ContextCapsule> = client
                .get(format!("{base_url}/v1/context/capsules"))
                .query(&params)
                .send_daemon()
                .await?
                .json()
                .await?;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&capsules)?);
            } else if capsules.is_empty() {
                println!("No matching capsules.");
            } else {
                println!("{:<28} {:<24} {:<18} {}", "ID", "TASK", "AGENT", "GOAL");
                println!("{}", "-".repeat(100));
                for capsule in capsules {
                    println!(
                        "{:<28} {:<24} {:<18} {}",
                        truncate(&capsule.id, 27),
                        truncate(&capsule.origin_task_id, 23),
                        truncate(&capsule.origin_agent, 17),
                        truncate(&capsule.goal, 60)
                    );
                }
            }
        }
        ContextCmd::Pin {
            content,
            space,
            kind,
            agent,
            task,
            json: JsonArgs { json: as_json },
        } => {
            let request = PinContextRequest {
                space_id: space,
                kind,
                content,
                source_agent: agent,
                task_id: task,
            };
            let note: SpaceMemoryNote = client
                .post(format!("{base_url}/v1/context/pin"))
                .json(&request)
                .send_daemon()
                .await?
                .json()
                .await?;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&note)?);
            } else {
                println!(
                    "Pinned {} `{}` to Space `{}`: {}",
                    note.kind, note.id, note.space_id, note.content
                );
            }
        }
    }
    Ok(())
}

async fn cmd_handoff(base_url: &str, request: HandoffRequest, as_json: bool) -> Result<()> {
    let result: HandoffResult = api_client(10_000)?
        .post(format!("{base_url}/v1/context/handoff"))
        .json(&request)
        .send_daemon()
        .await?
        .json()
        .await?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else {
        println!("Handoff file: {}", result.handoff_file);
        println!("Command:      {}", result.command_display);
        println!("Launched:     {}", result.launched);
        println!("{}", result.message);
    }
    anyhow::ensure!(result.ok, "Handoff failed");
    Ok(())
}

async fn cmd_source(base_url: &str, action: SourceCmd) -> Result<()> {
    let client = api_client(3000)?;
    match action {
        SourceCmd::List {
            json: JsonArgs { json: as_json },
        } => {
            let sources: Vec<SourceConfig> = client
                .get(format!("{base_url}/v1/sources"))
                .send_daemon()
                .await?
                .json()
                .await?;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&sources)?);
            } else {
                for s in sources {
                    println!(
                        "{:<18} {:<20} enabled={:<5} interval={}ms",
                        s.id, s.name, s.enabled, s.interval_ms
                    );
                }
            }
            Ok(())
        }
        SourceCmd::Run { id } => {
            client
                .post(format!("{base_url}/v1/sources/{id}/run"))
                .send_daemon()
                .await?
                .error_for_status()?;
            println!("Triggered refresh for source `{id}`");
            Ok(())
        }
        SourceCmd::Add {
            id,
            name,
            interval_ms,
            command,
        } => {
            let full_id = if id.starts_with("cli.") {
                id
            } else {
                format!("cli.{id}")
            };
            let source = SourceConfig {
                id: full_id.clone(),
                name,
                kind: SourceKind::Cli,
                enabled: true,
                interval_ms,
                timeout_ms: 5_000,
                command,
                command_windows: None,
                mode: CliMode::Poll,
                parser: CliParser::Auto,
                cwd: None,
                tags: vec!["cli".into()],
            };
            let saved: SourceConfig = client
                .put(format!("{base_url}/v1/sources/{full_id}"))
                .json(&source)
                .send_daemon()
                .await?
                .json()
                .await?;
            println!("Added CLI source `{}`: {:?}", saved.id, saved.command);
            Ok(())
        }
    }
}

async fn cmd_plugin(base_url: &str, action: PluginCmd) -> Result<()> {
    let client = api_client(4000)?;
    match action {
        PluginCmd::List {
            json: JsonArgs { json: as_json },
        } => {
            let plugins: Vec<PluginInfo> = client
                .get(format!("{base_url}/v1/plugins"))
                .send_daemon()
                .await?
                .json()
                .await?;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&plugins)?);
            } else if plugins.is_empty() {
                println!("No plugins installed.");
            } else {
                println!(
                    "{:<20} {:<10} {:<8} {:<8} {}",
                    "ID", "KIND", "ENABLED", "RUNNING", "NAME"
                );
                println!("{}", "-".repeat(78));
                for p in plugins {
                    println!(
                        "{:<20} {:<10} {:<8} {:<8} {}",
                        p.id,
                        format!("{:?}", p.kind),
                        p.enabled,
                        p.running,
                        p.name
                    );
                }
            }
            Ok(())
        }
        PluginCmd::Install { path } => {
            let toml = std::fs::read_to_string(&path)
                .with_context(|| format!("Failed to read plugin manifest {}", path.display()))?;
            let info: PluginInfo = client
                .post(format!("{base_url}/v1/plugins/install"))
                .json(&json!({ "toml": toml }))
                .send_daemon()
                .await?
                .json()
                .await?;
            println!("✓ Installed plugin `{}` ({:?})", info.id, info.kind);
            Ok(())
        }
        PluginCmd::Enable { id } => {
            let info: PluginInfo = client
                .post(format!("{base_url}/v1/plugins/{id}/enable"))
                .send_daemon()
                .await?
                .json()
                .await?;
            println!("✓ Enabled plugin `{}` (running={})", info.id, info.running);
            Ok(())
        }
        PluginCmd::Disable { id } => {
            let info: PluginInfo = client
                .post(format!("{base_url}/v1/plugins/{id}/disable"))
                .send_daemon()
                .await?
                .json()
                .await?;
            println!("✓ Disabled plugin `{}`", info.id);
            Ok(())
        }
        PluginCmd::Remove { id } => {
            client
                .delete(format!("{base_url}/v1/plugins/{id}"))
                .send_daemon()
                .await?
                .error_for_status()?;
            println!("✓ Removed plugin `{id}`");
            Ok(())
        }
    }
}

async fn cmd_node(base_url: &str, action: NodeCmd) -> Result<()> {
    let client = api_client(5000)?;
    match action {
        NodeCmd::List {
            json: JsonArgs { json: as_json },
        } => {
            let nodes: Vec<NodeInfo> = client
                .get(format!("{base_url}/v1/nodes"))
                .send_daemon()
                .await?
                .json()
                .await?;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&nodes)?);
            } else {
                println!(
                    "{:<18} {:<8} {:<10} {:<10} {:<24} {}",
                    "HOSTNAME", "LOCAL", "ONLINE", "PERM", "ADDRESS", "NODE ID"
                );
                println!("{}", "-".repeat(98));
                for n in nodes {
                    println!(
                        "{:<18} {:<8} {:<10} {:<10} {:<24} {}",
                        truncate(&n.hostname, 17),
                        if n.is_local { "yes" } else { "remote" },
                        if n.online { "online" } else { "offline" },
                        format!("{:?}", n.permission).to_lowercase(),
                        truncate(n.address.as_deref().unwrap_or("-"), 23),
                        n.node_id
                    );
                }
            }
            Ok(())
        }
        NodeCmd::PairInfo {
            json: JsonArgs { json: as_json },
        } => {
            let info: PairInfo = client
                .get(format!("{base_url}/v1/nodes/pair-info"))
                .send_daemon()
                .await?
                .json()
                .await?;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&info)?);
            } else {
                println!("Node:       {} ({})", info.hostname, info.node_id);
                println!("Address:    {}", info.listen_addr);
                println!("Pair Code:  {}", info.pair_code);
                println!("Public Key: {}", info.public_key);
                println!("Pair URI:   {}", info.pair_uri);
            }
            Ok(())
        }
        NodeCmd::Discover {
            json: JsonArgs { json: as_json },
        } => {
            let found: Vec<DiscoveredPeer> = client
                .get(format!("{base_url}/v1/nodes/discover"))
                .send_daemon()
                .await?
                .json()
                .await?;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&found)?);
            } else if found.is_empty() {
                println!("No LAN Lian peers discovered (UDP 47292).");
            } else {
                for p in found {
                    println!(
                        "{:<18} {:<8} {:<24} {}",
                        p.hostname, p.os, p.address, p.node_id
                    );
                }
            }
            Ok(())
        }
        NodeCmd::Add {
            id,
            name,
            address,
            pair_code,
            pubkey,
            ssh_target,
            ssh_remote_port,
        } => {
            let address = address.trim().to_owned();
            let ssh_target = ssh_target
                .map(|target| target.trim().to_owned())
                .filter(|target| !target.is_empty());
            anyhow::ensure!(!address.is_empty() || ssh_target.is_some(),
                "Provide a peer address with --addr (URL or host:port), or an SSH target with --ssh");
            if ssh_target.is_none() {
                let url = if address.contains("://") {
                    address.clone()
                } else {
                    format!("http://{address}")
                };
                let url = reqwest::Url::parse(&url)
                    .context("Invalid peer address; use a URL or host:port")?;
                anyhow::ensure!(
                    matches!(url.scheme(), "http" | "https" | "ws" | "wss")
                        && url.host_str().is_some(),
                    "Invalid peer address; use an HTTP/WS URL or host:port"
                );
            }
            let transport = if ssh_target.is_some() {
                PeerTransport::SshTunnel
            } else {
                PeerTransport::Direct
            };
            let peer = PeerConfig {
                id: id.unwrap_or_default(),
                name,
                address,
                transport,
                ssh_target,
                ssh_remote_port,
                public_key: pubkey,
                pair_code,
                permission: PeerPermission::Action,
                enabled: true,
            };
            let saved: PeerConfig = client
                .post(format!("{base_url}/v1/peers"))
                .json(&peer)
                .send_daemon()
                .await?
                .json()
                .await?;
            println!(
                "Saved peer `{}` ({:?}) -> {} (connecting in background; check with 'lian node list')",
                saved.id, saved.transport, saved.address
            );
            Ok(())
        }
        NodeCmd::Remove { id } => {
            client
                .delete(format!("{base_url}/v1/peers/{id}"))
                .send_daemon()
                .await?
                .error_for_status()?;
            println!("✓ Removed peer `{id}`");
            Ok(())
        }
        NodeCmd::Boards {
            node,
            json: JsonArgs { json: as_json },
        } => {
            let boards: Vec<BoardConfig> = client
                .get(format!("{base_url}/v1/nodes/{node}/boards"))
                .send_daemon()
                .await?
                .json()
                .await?;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&boards)?);
            } else {
                println!("Boards on node `{node}`:");
                for b in boards {
                    println!(
                        "  {:<12} {:<18} ({} widgets)",
                        b.id,
                        b.name,
                        b.widgets.len()
                    );
                }
            }
            Ok(())
        }
        NodeCmd::TrustList {
            json: JsonArgs { json: as_json },
        } => {
            let peers: Vec<TrustedPeer> = client
                .get(format!("{base_url}/v1/trusted-peers"))
                .send_daemon()
                .await?
                .json()
                .await?;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&peers)?);
            } else if peers.is_empty() {
                println!("No trusted inbound peers.");
            } else {
                for p in peers {
                    println!(
                        "{:<18} {:<10} {} ({})",
                        p.hostname,
                        format!("{:?}", p.permission).to_lowercase(),
                        p.node_id,
                        truncate(&p.public_key, 16)
                    );
                }
            }
            Ok(())
        }
        NodeCmd::SetPerm {
            node_id,
            permission,
        } => {
            let perm = match permission.to_ascii_lowercase().as_str() {
                "read" => PeerPermission::Read,
                "action" => PeerPermission::Action,
                "admin" => PeerPermission::Admin,
                other => anyhow::bail!("Invalid permission `{other}` (use read | action | admin)"),
            };
            let updated: TrustedPeer = client
                .patch(format!("{base_url}/v1/trusted-peers/{node_id}"))
                .json(&json!({ "permission": perm }))
                .send_daemon()
                .await?
                .json()
                .await?;
            println!(
                "✓ Updated trusted peer `{}` ({}) -> {:?}",
                updated.hostname, updated.node_id, updated.permission
            );
            Ok(())
        }
        NodeCmd::Revoke { node_id } => {
            client
                .delete(format!("{base_url}/v1/trusted-peers/{node_id}"))
                .send_daemon()
                .await?
                .error_for_status()?;
            println!("✓ Revoked trusted peer `{node_id}`");
            Ok(())
        }
    }
}

async fn cmd_cloud(base_url: &str, action: CloudCmd) -> Result<()> {
    let client = api_client(12_000)?;
    match action {
        CloudCmd::Status { json: as_json } => {
            let st: CloudStatus = client
                .get(format!("{base_url}/v1/cloud/status"))
                .send_daemon()
                .await?
                .json()
                .await?;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&st)?);
            } else {
                if let Some(ref wu) = st.cloud_web_url {
                    println!("Cloud Web URL: {wu}");
                }
                println!("Supabase URL:  {}", st.supabase_url);
                println!("Signed In:     {}", st.authenticated);
                if let Some(email) = st.email {
                    println!("Account:       {email}");
                }
                println!("Realtime:      {}", st.realtime_connected);
                println!("Cloud Nodes:   {}", st.cloud_node_count);
                if let Some(err) = st.last_error {
                    println!("Last Error:    {err}");
                }
            }
            Ok(())
        }
        CloudCmd::Login {
            email,
            password,
            web_url,
            supabase_url,
            anon_key,
        } => {
            let resolved_web_url = web_url.filter(|s| !s.trim().is_empty()).or_else(|| {
                std::env::var("LIAN_CLOUD_WEB_URL")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
            });
            let resolved_key = anon_key.filter(|s| !s.trim().is_empty()).or_else(|| {
                std::env::var("LIAN_SUPABASE_ANON_KEY")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
            });
            let resolved_url = supabase_url.filter(|s| !s.trim().is_empty()).or_else(|| {
                std::env::var("LIAN_SUPABASE_URL")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
            });
            let req = CloudAuthRequest {
                email,
                password,
                web_url: resolved_web_url,
                supabase_url: resolved_url,
                anon_key: resolved_key,
            };
            let resp = client
                .post(format!("{base_url}/v1/cloud/login"))
                .json(&req)
                .send_daemon_unchecked()
                .await?;
            let status = resp.status();
            if !status.is_success() {
                let txt = resp.text().await.unwrap_or_default();
                if status == reqwest::StatusCode::NOT_FOUND {
                    anyhow::bail!(
                        "Cloud login failed (HTTP 404 — running liand is outdated; restart with `lian daemon stop && lian daemon start`)"
                    );
                }
                anyhow::bail!("Cloud login failed (HTTP {status}): {txt}");
            }
            let st: CloudStatus = resp.json().await?;
            println!(
                "✓ Signed in to Lian Cloud as {} ({})",
                st.email.unwrap_or_default(),
                st.supabase_url
            );
            Ok(())
        }
        CloudCmd::Signup {
            email,
            password,
            web_url,
            supabase_url,
            anon_key,
        } => {
            let resolved_web_url = web_url.filter(|s| !s.trim().is_empty()).or_else(|| {
                std::env::var("LIAN_CLOUD_WEB_URL")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
            });
            let resolved_key = anon_key.filter(|s| !s.trim().is_empty()).or_else(|| {
                std::env::var("LIAN_SUPABASE_ANON_KEY")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
            });
            let resolved_url = supabase_url.filter(|s| !s.trim().is_empty()).or_else(|| {
                std::env::var("LIAN_SUPABASE_URL")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
            });
            let req = CloudAuthRequest {
                email,
                password,
                web_url: resolved_web_url,
                supabase_url: resolved_url,
                anon_key: resolved_key,
            };
            let resp = client
                .post(format!("{base_url}/v1/cloud/signup"))
                .json(&req)
                .send_daemon_unchecked()
                .await?;
            let status = resp.status();
            if !status.is_success() {
                let txt = resp.text().await.unwrap_or_default();
                if status == reqwest::StatusCode::NOT_FOUND {
                    anyhow::bail!(
                        "Cloud signup failed (HTTP 404 — running liand is outdated; restart with `lian daemon stop && lian daemon start`)"
                    );
                }
                anyhow::bail!("Cloud signup failed (HTTP {status}): {txt}");
            }
            let st: CloudStatus = resp.json().await?;
            println!(
                "✓ Signed up & signed in as {} ({})",
                st.email.unwrap_or_default(),
                st.supabase_url
            );
            Ok(())
        }
        CloudCmd::Logout => {
            let _: CloudStatus = client
                .post(format!("{base_url}/v1/cloud/logout"))
                .send_daemon()
                .await?
                .json()
                .await?;
            println!("✓ Signed out of Lian Cloud");
            Ok(())
        }
        CloudCmd::Sync => {
            let resp = client
                .post(format!("{base_url}/v1/cloud/sync"))
                .send_daemon_unchecked()
                .await?;
            let status = resp.status();
            if !status.is_success() {
                let txt = resp.text().await.unwrap_or_default();
                anyhow::bail!("Cloud sync failed (HTTP {status}): {txt}");
            }
            let st: CloudStatus = resp.json().await?;
            println!(
                "✓ Cloud sync complete · nodes={} · realtime={}",
                st.cloud_node_count, st.realtime_connected
            );
            Ok(())
        }
    }
}

async fn cmd_ui(base_url: &str, web: bool, tui: bool, no_open: bool) -> Result<()> {
    let token = load_daemon_token();
    if tui {
        let path = ui::tui_path()?;
        if no_open {
            println!("Lian TUI: {}", path.display());
            return Ok(());
        }
        return ui::launch_tui(&path, base_url, token.as_deref());
    }
    let url = format!("{}/", base_url.trim_end_matches('/'));
    if web {
        let health = api_client(1_500)?
            .get(format!("{base_url}/v1/health"))
            .send_daemon()
            .await;
        if let Err(error) = health {
            if no_open {
                println!("Lian Local Web UI: {url}");
            }
            anyhow::bail!("Local Web is offline at {url}. Run 'lian daemon start' before opening Local Web. ({})", concise_error(&error));
        }
        let target_url = ui::web_url(base_url, token.as_deref()).await;
        println!("Lian Local Web UI: {target_url}");
        if !no_open {
            open_in_browser(&target_url);
        }
        return Ok(());
    }

    if !no_open {
        ui::preflight_desktop()?;
    }
    let path = ui::desktop_path()?;
    if !no_open {
        ui::launch(&path, base_url, token.as_deref())?;
    }
    println!("Lian native desktop: {}", path.display());
    Ok(())
}

fn open_in_browser(url: &str) {
    #[cfg(target_os = "linux")]
    {
        let _ = Command::new("xdg-open")
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open")
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = Command::new("cmd")
            .args(["/C", "start", "", url])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

async fn cmd_doctor(base_url: &str, as_json: bool) -> Result<()> {
    let client = api_client(2000)?;
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));

    // 1. Daemon health + version
    let health: Option<HealthResponse> = match client
        .get(format!("{base_url}/v1/health"))
        .send_daemon()
        .await
    {
        Ok(resp) if resp.status().is_success() => resp.json().await.ok(),
        _ => None,
    };
    let sys_version: Option<SystemVersionInfo> = match client
        .get(format!("{base_url}/v1/system/version"))
        .send_daemon()
        .await
    {
        Ok(resp) if resp.status().is_success() => resp.json().await.ok(),
        _ => None,
    };
    let cloud: Option<CloudStatus> = match client
        .get(format!("{base_url}/v1/cloud/status"))
        .send_daemon()
        .await
    {
        Ok(resp) if resp.status().is_success() => resp.json().await.ok(),
        _ => None,
    };

    // 2. Local hook & tool detection
    let claude_settings = home.join(".claude").join("settings.json");
    let claude_detected = home.join(".claude").exists();
    let claude_hook_ok = std::fs::read_to_string(&claude_settings)
        .map(|s| s.contains("hook claude-code"))
        .unwrap_or(false);

    let codex_home = std::env::var("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| home.join(".codex"));
    let codex_detected = codex_home.exists();
    let codex_hook_ok = std::fs::read_to_string(codex_home.join("config.toml"))
        .map(|s| s.contains("hook") && s.contains("codex"))
        .unwrap_or(false);

    let orca_detected = home.join(".orca").exists();

    // 3. Local Web bundle
    let local_web_dir = resolve_web_dir();
    let web_bundle_ok = sys_version
        .as_ref()
        .map(|v| v.web_bundle_available)
        .unwrap_or_else(|| local_web_dir.is_some());

    let daemon_ok = health.is_some();
    let service_status = service::status(base_url).await?;
    let report = json!({
        "service": service_status,
        "ok": daemon_ok,
        "cli_version": env!("CARGO_PKG_VERSION"),
        "target_triple": current_target_triple(),
        "daemon": {
            "url": base_url,
            "online": daemon_ok,
            "version": sys_version.as_ref().map(|v| v.version.as_str()),
            "hostname": health.as_ref().map(|h| h.node.hostname.as_str()),
            "uptime_s": health.as_ref().map(|h| h.uptime_ms / 1000),
            "tasks": health.as_ref().map(|h| h.task_count).unwrap_or(0),
            "waiting": health.as_ref().map(|h| h.waiting_count).unwrap_or(0),
            "sources": health.as_ref().map(|h| h.source_count).unwrap_or(0),
            "plugins": health.as_ref().map(|h| h.plugin_count).unwrap_or(0),
            "peers": health.as_ref().map(|h| h.peer_count).unwrap_or(0),
        },
        "hooks": {
            "claude_code_detected": claude_detected,
            "claude_code_wired": claude_hook_ok,
            "codex_detected": codex_detected,
            "codex_wired": codex_hook_ok,
            "orca_detected": orca_detected,
        },
        "local_web": {
            "available": web_bundle_ok,
            "url": format!("{}/", base_url.trim_end_matches('/')),
            "dir": sys_version
                .as_ref()
                .and_then(|v| v.web_dir.clone())
                .or_else(|| local_web_dir.map(|p| p.to_string_lossy().to_string())),
        },
        "cloud": {
            "authenticated": cloud.as_ref().map(|c| c.authenticated).unwrap_or(false),
            "realtime_connected": cloud.as_ref().map(|c| c.realtime_connected).unwrap_or(false),
            "cloud_web_url": cloud.as_ref().and_then(|c| c.cloud_web_url.clone()),
            "supabase_url": cloud.as_ref().map(|c| c.supabase_url.clone()).unwrap_or_default(),
            "cloud_node_count": cloud.as_ref().map(|c| c.cloud_node_count).unwrap_or(0),
        },
    });

    if as_json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        if !daemon_ok {
            std::process::exit(1);
        }
        return Ok(());
    }

    println!(
        "Lian Doctor (v{} · {})",
        env!("CARGO_PKG_VERSION"),
        current_target_triple()
    );
    println!("{}", "-".repeat(64));
    if let Some(ref h) = health {
        println!(
            "  [OK]   liand online at {} (node={}, tasks={}, waiting={}, plugins={}, peers={})",
            base_url, h.node.hostname, h.task_count, h.waiting_count, h.plugin_count, h.peer_count
        );
    } else {
        println!(
            "  [FAIL] liand is offline at {} (start with `lian daemon start`)",
            base_url
        );
    }

    println!(
        "  [INFO] Service: {} (installed={}, active={})",
        service_status.service_manager, service_status.installed, service_status.service_active
    );

    if let Some(reason) = &service_status.fallback_reason {
        println!("  [INFO] Service fallback: {reason}");
    }
    if let Some(note) = &service_status.note {
        println!("  [INFO] {note}");
    }

    if claude_hook_ok {
        println!(
            "  [OK]   Claude Code hooks wired ({})",
            claude_settings.display()
        );
    } else if claude_detected {
        println!(
            "  [WARN] Claude Code detected but hooks not wired (run `lian setup claude-code`)"
        );
    } else {
        println!("  [INFO] Claude Code not detected");
    }

    if codex_hook_ok {
        println!("  [OK]   Codex notify hook wired");
    } else if codex_detected {
        println!("  [WARN] Codex detected but hook not wired (run `lian setup codex`)");
    } else {
        println!("  [INFO] Codex not detected");
    }

    if orca_detected {
        println!("  [OK]   Orca local directory detected (~/.orca)");
    }

    if web_bundle_ok {
        println!(
            "  [OK]   Local Web bundle available ({}/)",
            base_url.trim_end_matches('/')
        );
    } else {
        println!("  [INFO] Local Web bundle not installed (optional: `cd app && nsh package --target web -o ~/.lian/web`)");
    }

    if let Some(ref c) = cloud {
        if c.authenticated {
            println!(
                "  [OK]   Supabase Cloud signed in ({}, realtime={}, nodes={})",
                c.email.as_deref().unwrap_or("account"),
                c.realtime_connected,
                c.cloud_node_count
            );
        } else {
            println!("  [INFO] Supabase Cloud not signed in (optional; local-first mode active)");
        }
    }

    if !daemon_ok {
        std::process::exit(1);
    }
    Ok(())
}

fn find_sibling_bin(name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    #[cfg(windows)]
    let candidate = dir.join(format!("{name}.exe"));
    #[cfg(not(windows))]
    let candidate = dir.join(name);
    if candidate.exists() {
        Some(candidate)
    } else {
        None
    }
}

fn status_glyph(s: TaskStatus) -> &'static str {
    match s {
        TaskStatus::WaitingInput => "! WAITING",
        TaskStatus::Running => "● RUNNING",
        TaskStatus::Idle => "○ IDLE",
        TaskStatus::Succeeded => "✓ DONE",
        TaskStatus::Failed => "✕ FAILED",
        TaskStatus::Unknown => "? UNKNOWN",
    }
}

fn truncate(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}
