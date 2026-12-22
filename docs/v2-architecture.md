# Lian (涟) v2 — Architecture, Protocol & Performance Specification (10K-Star Evolution)

> **Author Role**: Lead / Architect (`claude code + gemini-4-neon-cc-format`)
> **Status**: Normative Specification for Implementation (`[Impl]`) & Verification (`[Review]`)
> **Compatibility**: Fully backward-compatible with v0.1 (`M0–M7`) REST/WS clients, CLI flags, and SQLite databases unless explicitly marked as a security fix (`P0`).

---

## 1. Product First-Principles & Architectural Shift

Human attention is the primary bottleneck of the multi-agent era. Users want **finished outcomes (Artifacts)** and **high-leverage decisions (Decisions)** — not a 24/7 firehose of PIDs, CPU ticks, and raw tool logs.

Lian v2 evolves from a flat status dashboard into a **Local-First Agentic Control Plane & Interoperable Context Fabric** built on three pillars:

1. **Outcome & Artifact First (`Calm by Default`)**: Running work stays quiet by default; only delivered `Artifact`s, blocking `Decision`s, and circuit-breaker alerts surface automatically. Process telemetry remains one click / one keypress (`Ctrl+Alt+N`) away.
2. **Space & Lian Explore (`App Store × GitHub` Remix Ecosystem)**: A `Space` packages observation sources, noise filters, artifact extractors, permissions, and declarative UI views into a shareable, git-native micro-app that users **Remix** (including via natural-language local AI Remix + hot reload).
3. **Interoperable Context Fabric (`LCP`)**: A vendor-neutral, local-first context capsule (`Lian Context Packet`) allowing any artifact or session to **Hand Off** cleanly across Claude Code, Codex, OpenCode, Gemini CLI, Cursor, and remote/cloud sandboxes.

```text
┌────────────────────────────────────────────────────────────────────────────┐
│  Clients (Thin, O(1) Normalized Reactive Store, Outcome-First)             │
│  Desktop (No-Chrome Titlebar + Space Workspace + Dynamic Island HUD + Tray)│
│  Web (Dual-Mode)  ·  TUI (Cell-Native Keyboard Shell)  ·  Mobile Companion │
└─────────────────────────────────┬──────────────────────────────────────────┘
                                  │ Authenticated Local WS (Arc<str> Shared,
                                  │ Tiered Subscription: badge|compact|detail)
                                  │ + Unix Socket / Named Pipe (full `lian hook` <1.00ms)
┌─────────────────────────────────▼──────────────────────────────────────────┐
│  `liand` v2 (Zero-Waste Rust Microkernel: <6MB bin, <10MB RSS, ~0% idle)   │
│                                                                            │
│  ┌──────────────┐ ┌───────────────────┐ ┌────────────────┐ ┌────────────┐ │
│  │ Fast Ingest  │ │ Event-Driven      │ │ OTLP GenAI +   │ │ Space Host │ │
│  │ • UDS/Pipe   │ │   Collectors      │ │ MCP Broker     │ │ • Capability│ │
│  │ • Auth HTTP  │ │ • `notify` watch  │ │ • /v1/otlp/*   │ │   Sandbox  │ │
│  │ • Zero-Copy  │ │ • Byte-offset tail│ │ • Shared Brain │ │ • HotReload│ │
│  └──────┬───────┘ │ • Adaptive Sysinfo│ └───────┬────────┘ └─────┬──────┘ │
│         └─────────┴─────────┬─────────┴─────────┴────────────────┘        │
│                             ▼                                              │
│  ┌──────────────────────────────────────────────────────────────────────┐  │
│  │ State Bus v2 (In-Memory Hot State + Semantic Hash + Guardrail Engine)│  │
│  │ • TaskItem + ArtifactItem + DecisionPrompt + AgentTelemetry          │  │
│  │ • Doom-Loop & Budget Circuit Breakers (sub-ms rule state machine)    │  │
│  │ • LCP Context Capsule Distiller & Cross-Agent Handoff Engine         │  │
│  └──────────────┬────────────────────────┬──────────────────────┬───────┘  │
│                 ▼                        ▼                      ▼          │
│  ┌──────────────────────┐   ┌────────────────────┐   ┌──────────────────┐  │
│  │ Async Batched SQLite │   │ Hybrid Fleet Mesh  │   │ Cloud Bridge v2  │  │
│  │ (Single Writer Thread│   │ (Ed25519 + Live    │   │ (Dirty-Set Batch │  │
│  │  0600 + OS Keychain) │   │  Revocation + Cloud│   │  + Transition-   │  │
│  │  5-10s flush + load) │   │  Sandbox Adapter)  │   │  Only Broadcast) │  │
│  └──────────────────────┘   └────────────────────┘   └──────────────────┘  │
└────────────────────────────────────────────────────────────────────────────┘
```

---

## 2. Zero-Trust Security Specification (`P0` — Blocking Gate)

All items in this section close verified vulnerabilities in `crates/liand` and `crates/lian-cli`.

### 2.1 Mandatory Local API & WebSocket Authentication (`crates/liand/src/api.rs`)
- **Middleware**: Add an axum middleware on all `/v1/*` routes **except** `GET /v1/health` (which returns non-sensitive summary only: `ok`, `version`, `node.hostname`, `uptime_ms`, counts — never tokens or paths) and `GET /api/lian-config.json` / `GET /.well-known/lian-cloud.json`.
- **Accepted credentials**:
  1. HTTP header: `Authorization: Bearer <token>` (constant-time byte comparison against `state.token`).
  2. WebSocket upgrade (`GET /v1/ws`): either `Authorization: Bearer <token>` header, OR `?token=<token>` query parameter (already generated by `DaemonInfo::ws_url()` in `crates/lian-core/src/rpc.rs:45`), OR first-frame `WsClientFrame::Auth { token }` within 2s before any snapshot is sent.
- **Local Web Zero-Friction Auth (No Login, No RCE)**:
  - When `liand` serves Local Web (`GET /`), it sets a `HttpOnly; SameSite=Strict; Path=/` session cookie `lian_local_session=<derived_token>` (or serves a same-origin `GET /api/local-bootstrap` guarded by strict `Origin` + `Sec-Fetch-Site: same-origin` check).
  - External websites cannot read the cookie or pass `Sec-Fetch-Site: same-origin`, eliminating browser-to-localhost RCE while preserving zero-login Local Web UX.
- **Strict CORS Policy**:
  - **Remove** `CorsLayer::new().allow_origin(Any).allow_methods(Any).allow_headers(Any)` from `/v1/*`.
  - `/v1/*`: allow only exact loopback origins (`http://127.0.0.1:<port>`, `http://localhost:<port>`, `http://[::1]:<port>`), or omit CORS headers entirely for non-browser clients.
  - `/api/lian-config.json` & `/.well-known/lian-cloud.json`: keep read-only `GET` `Access-Control-Allow-Origin: *`.

### 2.2 Secret Storage & File Permissions (`crates/liand/src/{db,mesh,cloud}.rs`)
- **Database file permissions**: Set `lian.db`, `lian.db-wal`, `lian.db-shm`, and `daemon.json` to `0o600` on Unix immediately on creation (and restrict parent `<data_dir>` to `0o700`); on Windows apply current-user-only DACL where supported.
- **Secret abstraction (`SecretStore`)**: Introduce a small trait in `crates/liand/src/secrets.rs`:
  - Primary: OS Keychain (`keyring` crate or platform-native backend: macOS Keychain, Windows Credential Manager, Linux Secret Service) for Ed25519 private key and Supabase `access_token`/`refresh_token`.
  - Fallback (headless Linux without D-Bus): encrypted-at-rest entry in `0o600` key file with explicit `lian doctor` notice.

### 2.3 Live Mesh Permission Enforcement (`crates/liand/src/mesh.rs`)
- Never trust the `PeerPermission` snapshot captured at WS handshake time (`mesh.rs:274`).
- Every inbound `TriggerRefresh`, `InvokeAction`, or remote admin command must look up `state.trusted_peers.get(&peer_node_id)` live and reject immediately (`403` / `ActionResult { ok: false }`) if revoked or downgraded.
- Log all remote `action` / `admin` invocations to an append-only local audit ring (`audit_log` table, capped at 2,000 rows).

### 2.4 Pinned Ed25519 Release Signature Verification (`crates/lian-cli/src/upgrade.rs`)
- Embed the official release Ed25519 public key constant `OFFICIAL_RELEASE_PUBKEY` in `crates/lian-cli/src/upgrade.rs`.
- By default, `lian upgrade` **requires** a valid `.sig` signature matching `OFFICIAL_RELEASE_PUBKEY` (or explicit `--pubkey` for forks). Allow `--allow-unsigned` only as an explicit opt-in flag for development builds.
- Fix `compare_semver`: implement full SemVer 2.0 prerelease precedence (`0.2.0-rc.1 < 0.2.0`, `0.2.0-alpha.1 < 0.2.0-beta.1`) instead of `.split('-').next()`.
- Fix shutdown race on Windows/Linux: after `POST /v1/system/shutdown`, poll PID exit / socket close up to 5s (50ms backoff) instead of fixed `sleep(450ms)`, and clean up stale `.old.exe` on mutating startup paths, never during a promised zero-write lifecycle preview.
- Wave 3 freezes per-installation ownership, manager-deferred mutation and synchronous zero-write `uninstall --dry-run --json` before cleanup/client/runtime initialization in [`v3-wave3-spec.md`](v3-wave3-spec.md). Preserve the pinned verifier; installer checksum verification and native NSH signing remain separate trust contracts.

### 2.5 Space Remix Capability Sandbox (`crates/lian-core/src/space.rs` + `crates/liand/src/spaces.rs`)
Every community or remixed `Space` operates under **explicit capability grants** declared in `space.toml`:

```toml
[permissions]
observe = ["claude-code", "codex", "orca"]   # Read-only task/artifact selectors
git_read = true                               # Read-only git status/diff/branch
notify = true                                 # Trigger HUD/OS notifications
network = ["api.github.com"]                  # Explicit host allowlist (empty by default)
exec = []                                     # Command allowlist; EMPTY by default!
```

- **Default-deny execution**: Any Space imported from Lian Explore starts with `exec = []` unapproved until the user explicitly confirms the **Permission Review Card** in UI or `--approve-permissions` in CLI.
- **No arbitrary shell injection**: `exec` entries use argv arrays (`["gh", "pr", "view", "--json", "..."]`), never `sh -c` interpolation with untrusted task fields.

---

## 3. 100× Performance & 50% Footprint Reduction Architecture

### 3.1 Build & Binary Slimming (`Cargo.toml`, `crates/*/Cargo.toml`)
Add workspace release profile to `/Cargo.toml`:
```toml
[profile.release]
opt-level = "z"        # Optimize for size & L1/L2 icache; benchmark vs "3" for liand
lto = "fat"
codegen-units = 1
strip = "symbols"
panic = "abort"
```
- Replace `tokio = { version = "1", features = ["full"] }` with minimal per-crate feature sets:
  - `lian-core`: **remove `tokio` dependency completely** (pure data & schema crate).
  - `liand`: `["rt-multi-thread", "net", "time", "sync", "macros", "process", "io-util", "signal"]` (2–4 worker threads max via `.worker_threads(2)` — a background daemon never needs 16 Tokio threads).
  - `lian-cli`: `["rt", "net", "time", "io-util"]` (`current_thread` runtime only, initialized **lazily** only for commands that need async).

**Targets**: `liand` < 6 MB (from 15 MB), `lian` < 3.5 MB (from 8.6 MB), `liand` idle RSS < 10 MB (from 25–40 MB).

### 3.2 `lian hook` Pre-Tokio Zero-Copy Fast Path (`crates/lian-cli/src/hook_fast.rs`)
Target latency: full ordinary CLI spawn + stdin + IPC **warm median < 1.00 ms** (user-approved amendment, 2026-12-22; previously 0.7 ms from 2026-12-15 and 0.80 ms earlier on 2026-12-22); raw UDS IPC **median < 0.5 ms**, measured separately. The historical **< 5 ms cold** target remains separate and is not established by the warm benchmark.

1. Change `crates/lian-cli/src/main.rs` from `#[tokio::main]` to synchronous `fn main() -> ExitCode`.
2. **Line 1 of `main()`**: inspect `std::env::args_os()`. If `argv[1] == "hook"` (or `--data-dir <dir> hook <provider>`), jump directly into `hook_fast::run()` — **zero Tokio init, zero Clap parsing, zero `reqwest`/`rustls` init, zero JSON parse/re-serialize**.
3. `hook_fast::run()` reads stdin into a stack/small `Vec<u8>` (capped at 256 KB), reads `<data_dir>/daemon.json` with a minimal fast extractor (port, token, optional `ipc_path`), and sends raw bytes via:
   - **Primary**: Local IPC (`UnixStream` at `<data_dir>/liand.sock` on Linux/macOS; Named Pipe `\\.\pipe\lian-<hash>` on Windows) using a 4-byte length-prefixed frame: `[u8 provider_len][provider_bytes][u8 token_len][token_bytes][raw_json_bytes]`.
   - **Fallback**: Direct `std::net::TcpStream::connect_timeout("127.0.0.1:<port>", 150ms)` writing raw HTTP/1.1 `POST /v1/hooks/<provider>` with `Authorization: Bearer <token>` and `Content-Length` — **immune to `HTTP_PROXY` / `ALL_PROXY`**.
4. Total timeout budget: **200 ms**; always exits `0` if `liand` is offline so Claude Code / Codex is never blocked.
5. Also add `.no_proxy()` to all local loopback `reqwest::Client` builders in `crates/lian-cli/src/main.rs:415`.

### 3.3 Eliminating Polling, Broadcast & SQLite Write Storms (`crates/liand/src/`)
1. **Async Batched SQLite Writer (`db.rs` + `state.rs`)**:
   - Remove synchronous `self.db.lock().save_task()` from `StateBus::upsert_task()` (`state.rs:233`).
   - Hot state lives purely in `DashMap<String, Arc<TaskItem>>`.
   - Mark dirty task IDs in a lock-free/lightweight `dirty_tasks` set; a **dedicated OS writer thread** flushes dirty local tasks + artifacts in a single SQLite transaction every **5 seconds** (or immediately on `SIGTERM`/`SIGINT` graceful shutdown).
   - Implement `Db::load_tasks()` on startup (restoring non-expired `Artifact`s and `Decision`s, pruning stale `Running` sessions via PID/TTL check) so SQLite is finally useful instead of write-only dead weight.
2. **Semantic Equality & Volatile Field Stripping (`state.rs`, `codex.rs`, `cli.rs`, `sysinfo_col.rs`)**:
   - **Never** embed ticking relative timestamps (`"Session active 12s ago"`) into `summary` or `metrics` (`codex.rs:172`); render relative time strictly on the client using `updated_at`.
   - **Never** embed volatile `duration_ms` into `metrics` or `badge` (`cli.rs:84,288,391,446`); store last run latency in a non-equality diagnostic field or `payload._meta`.
   - Compute a semantic `content_hash: u64` over stable fields (`status`, `severity`, `title`, `badge`, `summary`, `metrics`, `artifacts`, `decision`, `actions`, `parent_id`, `space_id`). If unchanged, skip SQLite dirty mark and WS broadcast completely.
3. **Event-Driven Collectors (`collectors/`)**:
   - Move all filesystem/SQLite/process calls off Tokio async worker threads into `spawn_blocking` or a 1-thread collector pool.
   - Use `notify` (`RecommendedWatcher` with 250ms debounce) on `~/.claude/sessions/`, `~/.codex/sessions/`, and `~/.orca/` WAL files. Maintain per-file `byte_offset` cursors for JSONL incremental tailing (fixes `codex.rs:137` unsorted `.take(12)` truncation bug by sorting by mtime descending).
   - Reuse a single shared `PidLivenessCache` (refreshed at most once per 10s, not per-file `System::new()` in `claude_code.rs:384`).
   - **`sysinfo_col.rs` Overhaul**:
     - Keep one persistent `Mutex<System>` instance (delete the double `new_all() + refresh_all()` and stop creating a fresh `System` on manual refresh).
     - Use a fixed-size `BinaryHeap` (Top-8) instead of allocating & sorting every OS process `String`.
     - **Deadband filter**: skip broadcast if `|cpu_delta| < 1.5%`, `|mem_delta| < 1.0%`, and top-3 process PIDs are unchanged.
     - **Adaptive Idle Sleep**: track `active_detail_subscribers: AtomicUsize`. When **0** clients are subscribed to `detail`/`sysinfo`, pause `sysinfo` polling completely (0% CPU, 0 broadcasts); resume immediately when a client opens a view containing `sysinfo`.
4. **Process & Stream Safety (`cli.rs`, `plugins.rs`)**:
   - `cli.rs:21`: set `.kill_on_drop(true)` on every spawned child command.
   - `cli.rs:169`: replace `Vec::remove(0)` with `VecDeque` + 150ms line-coalescing timer before `upsert_task`.
   - `plugins.rs:338`: spawn a dedicated background reader draining `stderr` into a 4 KB ring buffer (eliminating 64 KB pipe deadlock); store a `CancellationToken` per source/plugin so re-install/disable cleanly aborts prior poll loops and enabling a disabled CLI plugin reliably starts its loop.

### 3.4 Zero-Copy Tiered WebSocket Broadcast (`crates/liand/src/api.rs`)
- **Serialize once**: wrap outbound broadcast payloads in pre-serialized `Arc<SerializedFrame>` (`badge_json: Arc<str>`, `compact_json: Arc<str>`, `full_json: Arc<str>`), computed lazily only for tiers that have active subscribers.
- **Tiered subscription (`WsClientFrame::Subscribe { tier, space_id }`)**:
  - `badge` / `hud` clients (Tray, Floating HUD): **never** receive `raw` or `payload` (cuts wire payload by 10–50×).
  - `compact` clients (Dashboard Gallery): receive `TaskItem` + `artifacts` + `decision` + `telemetry`, omitting `raw` unless inspected (`GET /v1/tasks/:id/raw` on demand).
  - `detail` clients (Open Inspector / Process Drawer): receive full frames including `raw` and `payload`.
- **Fix `Ping` broadcast bug (`api.rs:754`)**: send `Pong` directly on that client's private `mpsc` channel, never via `state.tx`.
- **Fix `RecvError::Lagged` zombie bug (`api.rs:738`, `mesh.rs:206`, `cloud.rs:1103`)**: explicitly match `Err(RecvError::Lagged(_))` and push a fresh `Snapshot` (resync) instead of exiting the writer loop.
- **Cloud Sync v2 (`cloud.rs`)**: dirty-set batch upsert, single bulk `DELETE ... ?id=in.(...)` instead of N+1 deletes, Realtime Broadcast only on status/artifact/decision transitions (never on `sysinfo` ticks), and full RFC3339 parser (using `chrono` or proper offset/fractional parser).

### 3.5 Automated Performance Benchmark Gate (`benches/`)
Create `scripts/bench.sh` (using `hyperfine` + `/proc/<pid>/status` VmRSS / SQLite write counters) validating:
- Full ordinary `lian hook` warm-invocation median latency < 1.00 ms
- Raw UDS IPC median latency < 0.5 ms, measured and gated separately
- `liand` idle RSS < 10 MB (0 clients), < 14 MB (with 100 tasks)
- `liand` idle SQLite writes over 60s = 0
- `liand` idle WS frames over 60s = 0

---

## 4. Outcome-First Core Data Contracts (`crates/lian-core`)

All new fields use `#[serde(default, skip_serializing_if = "...")]` for strict backward compatibility.

### 4.1 `ArtifactItem` (First-Class Deliverable)
```rust
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    PreviewUrl,      // Local dev server, Vercel preview, Storybook URL
    Screenshot,      // Local PNG/WebP path or data URI (Computer Use / E2E / visual check)
    DiffSummary,     // Structured git diff summary (files, +ins, -del, key hunks)
    ReportMd,        // Concise Markdown conclusion / audit / research brief
    PullRequest,     // GitHub/GitLab PR link + checks status
    File,            // Generated artifact file (binary, video, CSV, PDF, bundle)
    MetricSnapshot,  // Benchmark or training final result card
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ArtifactItem {
    pub id: String,
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    pub kind: ArtifactKind,
    pub title: String,                    // Outcome headline, e.g. "Auth refactor ready (+142 / -89)"
    #[serde(default)]
    pub summary: String,                  // 1-2 sentence human verdict
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,              // URL or file path
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<serde_json::Value>, // Structured preview (image_path, diff_stats, md_excerpt)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_capsule_id: Option<String>, // Attached LCP capsule for instant Handoff
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<TaskAction>,         // e.g. ["Open Preview", "Hand off to Codex", "Accept & Archive"]
    #[serde(default)]
    pub archived: bool,
    pub created_at: i64,
}
```

### 4.2 `DecisionPrompt` (Structured Human-in-the-Loop Triage)
```rust
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct DecisionOption {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub primary: bool,
    #[serde(default)]
    pub danger: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct DecisionPrompt {
    pub id: String,
    pub question: String,                 // Single clear sentence: "Run `git push --force` on feat/auth?"
    #[serde(default)]
    pub evidence: String,                 // Concise proof snippet (never 500 lines)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_image: Option<String>,   // Optional screenshot thumbnail path
    #[serde(default)]
    pub options: Vec<DecisionOption>,     // Structured 1..=3 choices
    #[serde(default)]
    pub blocking_count: u16,              // Number of downstream tasks/subagents blocked by this
    pub created_at: i64,
}
```

### 4.3 `AgentTelemetry` (Progressive-Disclosure Detail Layer)
```rust
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AgentTelemetry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,            // e.g. "claude-opus-4-6", "gpt-5.4-codex"
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_used_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_max_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_hit_ratio: Option<f32>,     // 0.0..=1.0
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_hint: Option<TerminalHint>, // For 0.1s Deep Focus jump
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct TerminalHint {
    pub pid: Option<u32>,
    pub app: Option<String>,              // "ghostty" | "iterm2" | "wezterm" | "vscode" | "wt" | ...
    pub tmux_pane: Option<String>,        // e.g. "%12"
    pub zellij_session: Option<String>,
    pub window_id: Option<String>,
    pub cwd: Option<String>,
}
```

### 4.4 `TaskItem` v2 Extensions (`crates/lian-core/src/task.rs`)
Add optional fields to `TaskItem`:
- `pub space_id: Option<String>` — binds task to a `Space`.
- `pub artifacts: Vec<ArtifactItem>` — deliverables produced by this task.
- `pub decision: Option<DecisionPrompt>` — structured blocking prompt when `status == WaitingInput`.
- `pub telemetry: Option<AgentTelemetry>` — folded detail layer (Context %, Cost, TerminalHint).
- `pub context_capsule_id: Option<String>` — latest distilled LCP capsule ID.

Also fix existing schema mismatch between Rust `PluginInfo` (`crates/lian-core/src/plugin.rs:115`) and TS `PluginInfo` (`app/src/store/types.ts:102`) so both use canonical `kind: "declarative_cli" | "stdio_rpc"`, `path`, `command`, `last_error`.

---

## 5. `Space` & `Lian Explore` Specification (App Store × GitHub Remix Ecosystem)

### 5.1 `Space` Package Layout (`~/.lian/spaces/<slug>/`)
A Space is a **git-friendly directory** (or single `space.toml` for simple Spaces) unifying Sources, Noise Filters, Artifact Extractors, Permissions, and Presentation:

```text
~/.lian/spaces/pr-review-studio/
├── space.toml          # Declarative manifest, selectors, extractors, actions, permissions
├── view.json           # Optional declarative NSH layout & card template override
├── README.md           # Human & AI Remix description + preview screenshot reference
└── .remix.json         # Fork lineage (origin_repo, origin_sha, remixed_from, prompt_history)
```

### 5.2 `space.toml` v1 Schema (`crates/lian-core/src/space.rs`)
```toml
schema = "lian.space/v1"
id = "pr-review-studio"
name = "PR Visual Review Studio"
tagline = "Turn agent branches into reviewable screenshots, diff verdicts, and one-click merges."
version = "1.0.0"
icon = "git-pull-request"           # Lucide icon token
accent = "teal"                     # Semantic accent token
author = "junjiepro"
remixed_from = "github:junjiepro/lian-spaces/pr-review-studio@v1.0.0"

[attention]
mode = "outcome_first"              # "outcome_first" | "decisions_only" | "live_telemetry"
quiet_while_running = true          # Hide active process cards until Artifact or Decision arrives
notify_on = ["artifact", "decision", "guardrail"]

[permissions]
observe = ["claude-code", "codex", "orca", "git"]
git_read = true
notify = true
network = ["api.github.com"]
exec = []                           # Default-deny; explicit argv allowlist only after user consent

[[sources]]
id = "agents"
kind = "selector"
source_ids = ["claude-code", "codex", "orca"]
tags = ["repo:lian"]

[[sources]]
id = "git-diff"
kind = "cli"
command = ["git", "status", "-sb"]
cwd = "${space.repo_path}"
interval_ms = 15000
parser = "lines"

[[extractors]]
# Distills raw task completion / tool output into a first-class ArtifactItem
on_status = ["succeeded", "waiting_input"]
artifact_kind = "diff_summary"
title_template = "{{task.title}} — ready for review"

[[actions]]
id = "handoff_codex_review"
label = "Review with Codex"
kind = "lcp_handoff"
target_agent = "codex"
prompt = "Review the changes in this capsule for security and performance regressions."

[layout]
preset = "artifact_gallery"         # "artifact_gallery" | "decision_desk" | "bento" | "compare_branches"
```

### 5.3 Lian Explore Registry Contract (GitHub-Native, Zero Lock-In)
- Built-in default catalog URL: `https://raw.githubusercontent.com/junjiepro/lian-explore/main/index.json` (plus user-added custom registries or direct `github:<owner>/<repo>[/<subdir>]` URLs).
- `index.json` lists curated & community Spaces with `id`, `name`, `tagline`, `category` (`coding | ship | research | ops | personal`), `author`, `repo`, `sha256`, `preview_image`, `permissions_summary`, `remix_count`, `tags`.
- **CLI & REST API**:
  - `GET /v1/explore` — cached catalog list + search/category filter
  - `GET /v1/spaces` / `PUT /v1/spaces/:id` / `DELETE /v1/spaces/:id`
  - `POST /v1/spaces/remix` — clones Space into `~/.lian/spaces/<new_slug>`, records `.remix.json` lineage, pauses unapproved `exec` capabilities until user approves
  - `POST /v1/spaces/:id/ai-remix` — invokes the **10-Second Local AI Remix Loop**

### 5.4 The "10-Second Local AI Remix" Loop (Zero Model Lock-In)
Lian does **not** hardcode or bill any LLM API. It orchestrates the user's already-installed local agent (`claude`, `codex`, `opencode`, etc.):
1. User clicks **AI Remix** on any Space and enters one sentence (e.g. *"Adapt this release Space for pnpm + Vercel and alert me only when the preview URL is ready or build fails"*).
2. `liand` creates a staging copy `~/.lian/spaces/.staging/<slug>/`, injects the compact `space.toml` JSON Schema + user's existing detected tools, and spawns the user's preferred local agent CLI with a tight, scoped edit prompt.
3. `liand` runs deterministic **`lian space validate <dir>`** (schema check, permission diff check, selector lint).
4. If validation passes and no new `exec` permissions were introduced (or user approves the permission diff), `liand` atomically swaps the directory and **hot-reloads the Space live** into all connected UI surfaces!

---

## 6. `LCP` — Interoperable Context Packet Specification

Designed to bridge vendor silos (Claude Code ↔ Codex ↔ OpenCode ↔ Gemini CLI ↔ Cursor ↔ Cloud Sandboxes) with a tiny, human-readable, machine-deterministic bundle stored under `<data_dir>/capsules/<id>.json` (with a rendered Markdown projection for universal prompt/file injection).

### 6.1 `ContextCapsule` Schema (`crates/lian-core/src/context.rs`)
```rust
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ContextCapsule {
    pub schema: String,                   // "lian.lcp/v1"
    pub id: String,                       // "cap_<ulid/uuid>"
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    pub origin_agent: String,             // "claude-code" | "codex" | "opencode" | ...
    pub origin_task_id: String,
    pub goal: String,                     // Concise user objective
    #[serde(default)]
    pub verified_facts: Vec<String>,      // Grounded file:line findings, contracts, root causes
    #[serde(default)]
    pub decisions: Vec<String>,           // User-approved constraints & trade-offs
    #[serde(default)]
    pub changed_files: Vec<String>,       // Repo-relative paths touched
    #[serde(default)]
    pub artifact_ids: Vec<String>,        // Linked ArtifactItem IDs
    #[serde(default)]
    pub open_questions: Vec<String>,      // Remaining ambiguities or next steps
    #[serde(default)]
    pub env: ContextEnv,                  // repo_root, git_branch, git_head, active_urls
    pub created_at: i64,
}
```

### 6.2 Handoff & Space Shared Brain Workflows
- **Endpoints & CLI**:
  - `POST /v1/context/distill` (`lian context distill <task_id>`) — extracts a `ContextCapsule` deterministically from task metadata, git diff/branch, linked artifacts, and recent session JSONL tail (zero external LLM cost required for fast baseline distillation; optional agent-assisted summary).
  - `POST /v1/context/handoff` (`lian handoff <task_id> --to <codex|claude-code|opencode|clipboard>`) — writes capsule to `.lian-handoff.md` (or temp file) and launches/copies the clean handoff command for the target agent.
- **MCP Shared Brain (`crates/lian-cli/src/mcp.rs`)**:
  - Add 4 interoperable MCP tools so agents in the same Space stop duplicating work or colliding on files:
    1. `lian_artifact_publish` — agent publishes a structured `ArtifactItem` directly to the user's gallery.
    2. `lian_context_read` — read the active Space's pinned facts, decisions, and latest capsules.
    3. `lian_context_pin` — append a verified finding or decision to Space memory.
    4. `lian_files_claim` — advisory file-edit lease so parallel Claude/Codex agents see which files another agent is editing.

---

## 7. Deep Focus Engine, OTLP Receiver & Guardrails

### 7.1 Cross-Platform 0.1s Deep Focus Engine (`crates/liand/src/focus.rs`)
Replaces the broken stub in `crates/liand/src/actions.rs:152-204`. Dispatches by `TerminalHint`:
1. **Multiplexer first (if `tmux_pane` / `zellij_session` present)**: run `tmux select-window` + `tmux select-pane -t <pane>` before focusing the outer terminal window.
2. **macOS**: AppleScript / `osascript` + bundle-ID adapters for Ghostty, iTerm2 (match session tty/cwd), WezTerm (`wezterm cli activate-pane`), Kitty (`kitty @ focus-window`), Terminal.app, Warp, VS Code / Cursor (`code --reuse-window <cwd>`), Orca.
3. **Linux**: detect `$HYPRLAND_INSTANCE_SIGNATURE` (`hyprctl dispatch focuswindow`), `$SWAYSOCK` (`swaymsg`), GNOME/KWin D-Bus, falling back to X11 `wmctrl`/`xdotool` matched by PID ancestry or `cwd`.
4. **Windows**: Win32 `EnumWindows` + `GetWindowThreadProcessId` walking parent PID chain to match Windows Terminal / WezTerm / VS Code / Cursor, calling `ShowWindow(SW_RESTORE)` + `SetForegroundWindow`.

### 7.2 Built-In Local OTLP GenAI Receiver (`crates/liand/src/otlp.rs`)
- Expose `POST /v1/otlp/traces` and `POST /v1/otlp/metrics` (JSON OTLP subset) on `liand` (authenticated by local token).
- Maps OpenTelemetry GenAI semantic attributes (`gen_ai.system`, `gen_ai.request.model`, `gen_ai.usage.input_tokens`, `gen_ai.usage.output_tokens`, `gen_ai.usage.cache_read_input_tokens`) directly into `AgentTelemetry` without fragile regexes.

### 7.3 Silent Guardrail State Machine (`crates/liand/src/guardrails.rs`)
Pure in-memory ring per active `task_id` (< 200 bytes/task):
- **Doom Loop Detector**: tracks last 8 `(tool_name, normalized_error_hash)` events. If the same failing signature repeats `>= 4` times within 3 minutes → raises `DecisionPrompt` (`"Agent appears stuck in a loop — Pause or Inspect?"`) with `severity: Critical`.
- **Context Watermark Guard**: when `context_used_tokens / context_max_tokens >= 0.85` → emits a calm, one-click action `"Context 85% full — Distill Capsule & Continue Fresh"`.
- **Daily / Space Cost Guard**: optional configurable USD ceiling in `space.toml` or global config → alerts before runaway overnight spend.

---

## 8. Native Daemon Lifecycle & Distribution (`Phase 4`)

- Move service lifecycle management into **`lian daemon install / uninstall / start / stop / restart / status / logs`** (`crates/lian-cli/src/service.rs`):
  - **Linux**: `systemd --user` unit (`~/.config/systemd/user/liand.service`) with graceful stop before `lian upgrade`.
  - **macOS**: LaunchAgent using modern `launchctl bootstrap gui/$(id -u)` / `bootout` (retiring deprecated `launchctl load -w`).
  - **Windows**: Scheduled Task (`schtasks` / Win32 Task Scheduler COM API running `liand.exe` hidden at logon) — **completely removing `.vbs` (`WScript.Shell`)**.
- **Release Matrix Additions**:
  - Add **Headless Server archive** (`lian-headless-<tag>-<target>.tar.gz`, containing only `liand` + `lian` + `plugins/`, < 9 MB).
  - Add `macos` build/test job to `ci.yml` and `aarch64-pc-windows-msvc` to `release.yml`.
  - Relax brittle exact NSH version equality (`0.9.0`) to semver-compatible `>=0.9.0 <0.10.0` with pinned CI default.
  - Package manager automation: Homebrew tap formula/cask, Winget manifest, Scoop manifest, `cargo-binstall` metadata, AUR `lian-bin`, Nix Flake.
