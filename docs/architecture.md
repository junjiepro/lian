# Lian (涟) — System Architecture & Protocol Specification

> Version: 0.1 (M0–M1 Implementation Spec + M2–M4 Boundaries)
> Primary Targets: **Windows 10/11 & Linux** (Desktop + TUI + CLI), expanding to macOS / iOS / Android / Web via Native Shell.

---

## 1. Architectural Overview

Lian splits **collection/state/sync** (`liand` Rust daemon) from **presentation** (`app/` Native Shell UI & `lian` CLI).

```text
┌───────────────────────────────────────────────────────────────────────────┐
│  Clients (Thin, Stateless-First)                                          │
│                                                                           │
│  [Native Shell App (`app/`)]                 [CLI (`lian`)]               │
│   ├─ System Tray + Popup (`Tray.set`)         ├─ lian status [--json]     │
│   ├─ Floating HUD (`Window kind="panel"`)     ├─ lian watch [--ndjson]    │
│   ├─ Standalone Dashboard (`kind="normal"`)   ├─ lian emit ...            │
│   └─ TUI (`ratatui` NSH target)               ├─ lian hook <provider>     │
│                                               └─ lian board / plugin ...  │
└───────────────────────────────┬───────────────────────────────────────────┘
                                │ Loopback HTTP + WebSocket (127.0.0.1:<port>)
                                │ + fast Unix Socket / Named Pipe for `lian hook`
┌───────────────────────────────▼───────────────────────────────────────────┐
│  `liand` (Rust Background Daemon — Low CPU / Low RAM, No Login Needed)    │
│                                                                           │
│  ┌──────────────┐  ┌──────────────────┐  ┌─────────────────────────────┐  │
│  │ Hook & Event │  │ Collector Engine │  │ Plugin Host                 │  │
│  │ Ingest API   │  │ • CLI Poll/Stream│  │ • L1 Declarative TOML       │  │
│  │ (HTTP/IPC)   │  │ • File/DB Watch  │  │ • L2 stdio JSON-RPC (M2)    │  │
│  └──────┬───────┘  │ • Builtin Sysinfo│  └──────────────┬──────────────┘  │
│         │          └────────┬─────────┘                 │                 │
│         └───────────────────▼───────────────────────────┘                 │
│                   ┌───────────────────────────┐                           │
│                   │ State Bus & Deduplicator  │  (In-memory DashMap +     │
│                   │ (TaskItem normalization & │   tokio::broadcast delta) │
│                   │  Orca/Agent parent link)  │                           │
│                   └─────────────┬─────────────┘                           │
│                                 │                                         │
│         ┌───────────────────────┼───────────────────────┐                 │
│         ▼                       ▼                       ▼                 │
│  ┌─────────────┐      ┌──────────────────┐     ┌────────────────────┐     │
│  │ Local SQLite│      │ Peer Mesh (M3)   │     │ Cloud Bridge (M4)  │     │
│  │ (WAL mode)  │      │ LAN / Tailscale  │     │ Supabase Auth +    │     │
│  │ Config+Snap │      │ / SSH WS Tunnel  │     │ Realtime Broadcast │     │
│  └─────────────┘      └──────────────────┘     └────────────────────┘     │
└───────────────────────────────────────────────────────────────────────────┘
```

### Why Loopback HTTP/WS + Optional IPC?
- **Cross-platform parity on Windows & Linux**: Loopback `http://127.0.0.1:47291` (with a random local bearer token stored in `~/.lian/daemon.json` with `0600` perms) works identically from Rust CLI, NSH QuickJS/TSX (`fetch` / `WebSocket`), browsers, and SSH port-forwards (`ssh -L`).
- `lian hook` can POST to `127.0.0.1:<port>/v1/hooks/<provider>` with a 200ms connect/write timeout — completes in <3ms locally and never blocks Claude Code or Codex if `liand` is stopped.

---

## 2. Core Data Contracts (`crates/lian-core`)

All structs serialize with `serde` (`#[serde(rename_all = "snake_case")]`) and mirror TypeScript interfaces in `app/src/store/types.ts`.

### 2.1 `TaskItem` (Unified Status Envelope)

```rust
pub enum TaskStatus {
    Running,       // Actively executing / thinking / calling tools
    WaitingInput,  // HIGHEST ATTENTION: approval, question, awaiting prompt
    Idle,          // Alive/open but not working
    Succeeded,     // Completed cleanly
    Failed,        // Errored / non-zero exit / rate limited
    Unknown,       // Stale heartbeat or unparseable
}

pub enum TaskSeverity {
    Info,
    Attention,     // Triggers subtle badge/pulse (e.g. WaitingInput)
    Warning,
    Critical,      // Triggers error highlight
}

pub struct TaskItem {
    pub id: String,                 // Stable key, e.g. "claude:sess_abc" or "cli:docker-info"
    pub node_id: String,            // Local node UUID or remote node id
    pub source_id: String,          // Plugin/source id, e.g. "claude-code", "orca", "cli.docker"
    pub parent_id: Option<String>,  // Hierarchy link, e.g. Orca worktree -> Claude session
    pub kind: String,               // "agent.session" | "orca.worktree" | "cli.snapshot" | "sys.host"
    pub title: String,              // Short display name, e.g. "lian (main)" or "Docker Info"
    pub status: TaskStatus,
    pub severity: TaskSeverity,
    pub progress: Option<f32>,      // 0.0..=1.0 when deterministic
    pub tags: Vec<String>,          // e.g. ["repo:lian", "branch:main", "model:opus"]

    // Multi-granularity display tiers (powers Board ViewLevel):
    pub badge: String,              // Minimal: "Waiting" / "3 up" / "CPU 18%"
    pub summary: String,            // Compact: 1-line human summary
    pub metrics: Vec<MetricKv>,     // Compact/Detail key-value pairs [{ label, value, unit?, tone? }]
    pub payload: serde_json::Value, // Detail: structured JSON (containers, tool timeline, processes)
    pub raw: Option<String>,        // Optional raw stdout/log tail (never cloud-synced by default)

    // Future interactivity (M2+):
    pub actions: Vec<TaskAction>,

    pub started_at: Option<i64>,    // Unix ms
    pub updated_at: i64,            // Unix ms
    pub ttl_ms: Option<u64>,        // Auto-mark stale/expired if no refresh
}

pub struct MetricKv {
    pub label: String,
    pub value: String,
    pub unit: Option<String>,
    pub tone: Option<String>,       // "neutral" | "ok" | "warn" | "danger"
}

pub struct TaskAction {
    pub id: String,
    pub label: String,
    pub kind: String,               // "focus_window" | "open_url" | "rerun" | "dismiss" | "plugin_rpc"
    pub danger: bool,
}
```

### 2.2 `BoardConfig` & Multi-Granularity Presentation

A watched source runs **once** in `liand`. Boards only declare **what to show** and **how dense to render it**:

```rust
pub enum ViewLevel {
    Hidden,   // Explicitly excluded
    Badge,    // Minimal pill: status dot + title + badge
    Compact,  // Summary card: title + status + 1-line summary + up to 3 metrics
    Detail,   // Full inspector card: structured table / payload / logs / actions
}

pub struct BoardConfig {
    pub id: String,
    pub name: String,
    pub layout: BoardLayout,        // "grid" | "columns" | "list" | "hud"
    pub widgets: Vec<WidgetBinding>,
}

pub struct WidgetBinding {
    pub id: String,
    pub title_override: Option<String>,
    pub selector: TaskSelector,     // Filter by node_ids, source_ids, kinds, statuses, tags
    pub view_level: ViewLevel,      // Badge | Compact | Detail
    pub renderer: String,           // "auto" | "agent-card" | "kv-grid" | "table" | "raw-log" | "<plugin-tsx>"
    pub col_span: u8,               // Grid span (1..=4)
    pub sort_order: i32,
}
```

> Example fulfilling Requirement #5:
> - `docker-info` is collected once every 15s by `liand`.
> - Board A ("Agent Focus"): no selector matches `cli.docker` → not shown.
> - Board B ("Dev Overview"): matches `cli.docker` with `view_level: "compact"` → shows `Docker: 4 running / 12 images`.
> - Board C ("Infra Detail"): matches `cli.docker` with `view_level: "detail"`, `renderer: "kv-grid"` → shows full Engine version, CPUs, RAM, container breakdown.

---

## 3. Local API & Realtime Protocol (`liand`)

Base URL: `http://127.0.0.1:<port>/v1` (default port `47291`, actual port & token written to `<data_dir>/daemon.json`).

### REST Endpoints
| Method & Path | Purpose |
| :--- | :--- |
| `GET /v1/health` | Node info, version, uptime, connected peers |
| `GET /v1/tasks` | Snapshot of all current `TaskItem`s (supports `?status=waiting_input&source=claude-code&node=local`) |
| `POST /v1/tasks/emit` | Upsert a `TaskItem` (used by `lian emit`, external scripts, agents) |
| `DELETE /v1/tasks/:id` | Dismiss / clear a task item |
| `POST /v1/hooks/:provider` | Fast ingest endpoint for `claude-code`, `codex`, `orca` hooks |
| `GET /v1/boards` / `PUT /v1/boards/:id` | List / save declarative Board configs |
| `GET /v1/sources` / `PUT /v1/sources/:id` | List / configure active collectors & CLI commands |
| `POST /v1/sources/:id/run` | Trigger immediate refresh of a pull source |

### WebSocket Stream (`GET /v1/ws`)
- On connect, server immediately sends `Snapshot { node, tasks, boards }`.
- Thereafter streams compact delta frames:
  - `TaskUpsert { task }`
  - `TaskRemove { id }`
  - `BoardUpdated { board }`
  - `NodeStatus { node_id, online }`
- Clients can send lightweight commands: `Subscribe { board_id? }`, `TriggerRefresh { source_id }`, `InvokeAction { task_id, action_id }`.

---

## 4. Phase 1 Collectors (Windows + Linux)

### 4.1 Generic CLI Collector (`cli`)
Supports 3 execution modes configured per source:
1. **`poll`** (one-shot interval, e.g. `docker info --format json` every 15s): runs with timeout, parses stdout via built-in parser (`json`, `regex`, `lines`, or `raw`).
2. **`stream`** (long-running process, e.g. `docker events --format '{{json .}}'`): reads line-by-line without spawning new processes.
3. **`builtin:sysinfo`** (Rust `sysinfo` crate): cross-platform CPU / memory / top-N processes — solves the `top` CLI incompatibility between Linux (`top -bn1`), macOS (`top -l 1`), and Windows (no `top`) with near-zero overhead. Users can still configure raw `top -bn1` via `cli` poll if desired.

### 4.2 Claude Code Collector (`claude-code`)
- **Primary (Push — Real-time, ~0 idle CPU)**:
  - `lian plugin setup claude-code` registers lightweight hooks in `~/.claude/settings.json` calling `lian hook claude-code` for:
    - `SessionStart` → `status: Idle`
    - `UserPromptSubmit` / `PreToolUse` → `status: Running`, `summary: "Using <tool_name>..."`
    - `Notification` (permission prompt / elicitation / idle) → `status: WaitingInput`, `severity: Attention`
    - `Stop` → `status: WaitingInput` or `Idle` (with last turn finish timestamp)
    - `SessionEnd` → remove or mark `Succeeded`
- **Secondary (Passive Discovery & Liveness)**:
  - Lightweight scan of `~/.claude/sessions/` and process liveness check every 5–10s so sessions started before Lian or killed abruptly never stay stuck as `Running`.

### 4.3 Codex Collector (`codex`)
- **Primary (Push)**:
  - `lian plugin setup codex` wires `~/.codex/config.toml` `notify = ["lian", "hook", "codex"]` to capture turn completions and approval waits.
- **Secondary (Watcher)**:
  - Tails active session JSONL files under `~/.codex/sessions/` (or `CODEX_HOME/sessions`) to update running tool state and mark dead sessions stale.

### 4.4 Orca Collector (`orca`) — Passive, Zero-CLI UX
Since the user operates Orca primarily through the Orca App (not manual CLI commands), Lian observes Orca passively via a **version-isolated `OrcaAdapter`**:
- **Signal sources** (checked gracefully if present on Windows/Linux):
  1. Read-only SQLite inspection of `~/.orca/agent-session-domain.db` (opened with `SQLITE_OPEN_READ_ONLY` + busy timeout, watching WAL mtime so it only queries when changed).
  2. `~/.orca/orca-stats.json` & `~/.orca/provider-processes/` & `~/.orca/orcad.lock` for daemon liveness, active providers, and stats.
  3. Optional Orca hook / MCP bridge when configured.
- **Parent-Child Deduplication (Core UX Feature)**:
  - Orca spawns Claude Code / Codex sessions inside worktrees.
  - `StateBus` matches Claude/Codex `cwd` / PID ancestry / session ID against Orca worktree/session records and sets `parent_id = Some(orca_worktree_id)`.
  - UI renders them nested (`Orca Worktree → Claude Code`) instead of showing duplicate cards!

---

## 5. Desktop UX & Window Architecture (Native Shell `nsh/desktop`)

Lian Desktop runs as a **single-instance (`singleInstance: true`)** NSH app with **3 coordinated surfaces** sharing one reactive store:

| Surface | NSH Primitive | Role & Behavior |
| :--- | :--- | :--- |
| **1. System Tray & Quick Popup** | `Tray.set(...)` + `Window kind="popup"` | Always available in Windows notification area / Linux StatusNotifierItem. Icon reflects aggregate state (normal / attention dot when any agent is `WaitingInput` / red on `Failed`). Click opens compact popup listing active & waiting tasks. |
| **2. Lightweight Floating HUD (轻量浮窗)** | `Window kind="panel" level="floating" activate={false}` | Compact pill/strip or mini-stack pinned to screen corner alongside Orca & terminals. Never steals keyboard focus. Shows live count + current `WaitingInput` / `Running` badges. Click expands or opens Dashboard. Toggleable via `GlobalShortcut` (e.g. `Ctrl+Alt+L`). |
| **3. Standalone Dashboard (独立仪表盘)** | `Window kind="normal"` | Full multi-board workspace: left/top Board switcher, configurable Grid/List of `Badge / Compact / Detail` cards, Source & Plugin manager, live inspector drawer. Closing hides to Tray rather than killing `liand`. |
| **4. TUI** | NSH `tui` (`ratatui`) target | Same reactive store & board definitions rendered in terminal for SSH / Linux server / keyboard-centric users. |

### Windows & Linux Portability Notes (from `nsh/desktop`)
- **Linux**: Compositors (Wayland/GNOME/Hyprland) may restrict window placement or tray click bounds; always provide a fallback centered/corner placement and ensure `Dashboard` & `Floating HUD` are reachable via both Tray menu and `lian ui` CLI command.
- **Windows**: Tray titles are not rendered in Win32 notification area — rely on dynamic tray icon states + rich tooltip (`"Lian — 2 running, 1 waiting input"`).
- **Design System First**: Establish `app/src/ui/` (semantic theme tokens for light/dark + status tones `running/waiting/ok/failed` + wrapped `nsh/base` controls) before building screens, following `.claude/skills/nsh-design-guides`.

---

## 6. Plugin Architecture (Phased Evolution)

- **L1 Declarative Plugins (M1–M2)**: `plugin.toml` defining `id`, `name`, `collector` (`cli` / `hook` / `file`), `parser` (`json` / `regex` / `lines`), and default `renderer` / `view_level`. Ships built-in `plugins/` folder + user `~/.lian/plugins/`.
- **L2 External Process & Custom UI Plugins (M2–M3)**:
  - Collector side: **stdio JSON-RPC** subprocess (language-agnostic, crash-isolated, MCP-like ergonomics).
  - View side: **Native Shell signed sandboxed TSX packages** for custom interactive widgets.

---

## 7. Multi-Machine Mesh (M3) & Supabase Cloud Sync (M4) Boundaries

Designing these boundaries now avoids rewrites later:

1. **Multi-Machine Direct Mesh (M3 — No Login Required)**:
   - Each `liand` generates an Ed25519 keypair + `node_id`.
   - Connect peers over **Tailscale / LAN (mDNS) / SSH tunnel** via the **same `/v1/ws` protocol** (authenticated by paired device key).
   - Remote `TaskItem`s simply carry their `node_id`; Boards automatically aggregate local + remote tasks.
2. **Two-Tier Supabase Cloud Sync (M4 — Logged-in App & Mandatory-Login Web)**:
   - **Control Plane (Supabase Postgres + RLS)**: User account, registered nodes, Board configs, plugin manifests, last-known task summaries.
   - **Live Data Plane (Supabase Realtime Broadcast + Presence)**: Ephemeral pub/sub for live status transitions (`running → waiting_input`) and remote action relay — **never write high-frequency polling ticks to Postgres**.
3. **Security Guardrails (RCE Prevention)**:
   - Node permissions are strictly tiered: `read` (view status) < `action` (run whitelisted actions) < `admin` (create/edit arbitrary CLI commands — **disabled remotely by default**).
   - `TaskItem.raw` is **local-only by default** (excluded from cloud sync unless explicitly opted in).

---

## 8. Dual-Mode Web Architecture & Cloud Config Discovery (M5)

Lian ships **one** static NSH Web bundle (`nsh package --target web`) that seamlessly adapts at runtime to **two deployment modes**, with zero hardcoded Supabase URLs in the repository.

### 8.1 Mode Comparison

| Aspect | Mode A: Local Web (`mode: "local"`) | Mode B: Cloud Platform Web (`mode: "cloud"`) |
| :--- | :--- | :--- |
| **Host** | Served directly by local `liand` (`http://127.0.0.1:47291/`) or local `nsh run --target web` | Deployed to Cloudflare Pages, Vercel, Netlify, GitHub Pages, or self-hosted Nginx/Docker |
| **Authentication** | **Optional** (zero-login local-first, identical to Desktop; optional Cloud drawer to connect `liand` to Supabase) | **Mandatory** (`CloudAuthScreen` blocks access until authenticated via Supabase Auth) |
| **Data Transport** | Local `ws://<host>/v1/ws` + `/v1/*` HTTP API | Supabase PostgREST (Control Plane) + Realtime Broadcast (Live Data Plane) |
| **Supabase Config** | User-configured only when enabling Cloud sync (via `--web-url` or manual URL + key) | **Auto-discovered** from same-origin `/api/lian-config.json` (login form only asks Email + Password) |
| **External Discovery** | Reports `mode: "local"` | Exposes public `/api/lian-config.json` (and `/.well-known/lian-cloud.json`) for CLI / Desktop / Mobile auto-configuration |

### 8.2 Runtime Config Discovery Contract (`GET /api/lian-config.json`)

Every Lian Web origin exposes a lightweight, cacheable, CORS-enabled JSON document (`Access-Control-Allow-Origin: *`, `Cache-Control: public, max-age=300`):

- **Cloud Platform Web response** (generated at deploy/CI time or served by Edge/Nginx from platform env vars):
  ```json
  {
    "version": "1",
    "mode": "cloud",
    "app_version": "0.2.0",
    "supabase_url": "https://<project-ref>.supabase.co",
    "supabase_anon_key": "sb_publishable_...",
    "default_locale": "en",
    "update_manifest_url": "https://releases.example.com/lian/latest.json"
  }
  ```
  - **Alias**: `GET /.well-known/lian-cloud.json` returns the exact same payload so pure static hosts without custom routing work out of the box.
  - **Security invariant**: Only `supabase_url` and the public `supabase_anon_key` / `sb_publishable_*` key may appear here — **never** `service_role`, `sb_secret_*`, or database credentials. All data access remains guarded by Supabase per-user RLS.

- **Local `liand` Web response** (`GET http://127.0.0.1:47291/api/lian-config.json`):
  ```json
  {
    "version": "1",
    "mode": "local",
    "app_version": "0.2.0",
    "daemon_http_url": "http://127.0.0.1:47291",
    "daemon_ws_url": "ws://127.0.0.1:47291/v1/ws"
  }
  ```

- **Web Boot Resolution Algorithm** (`app/src/store/webConfig.ts`):
  1. On `platform.os === "web"`, fetch same-origin `/api/lian-config.json` (fallback `/.well-known/lian-cloud.json`) with a 2.5s timeout before rendering the shell.
  2. If `mode === "local"` → boot **Local Mode** (connect directly to `daemon_ws_url`, no login required, `CloudDrawer` optional, full `Sources` & LAN Mesh available).
  3. If `mode === "cloud"` → boot **Cloud Mode** (mandatory `CloudAuthScreen`; pre-populate `supabaseUrl` & `anonKey` from config and collapse the project settings section so users only type Email + Password).
  4. If config returns `404` / network error:
     - If `window.location.hostname` is `localhost`, `127.0.0.1`, or `::1` AND `/v1/health` responds `200` → boot **Local Mode**.
     - Otherwise → boot **Cloud Mode** with manual Supabase Project URL & Publishable Key inputs expanded.

### 8.3 CLI & Native App Discovery Flow (`--web-url`)

Users never need to copy-paste raw Supabase URLs or publishable keys onto every machine:

```bash
# CLI (resolves supabase_url + supabase_anon_key from <CLOUD_WEB_URL>/api/lian-config.json)
lian cloud login  --web-url https://lian.example.com --email you@example.com --password '...'
lian cloud signup --web-url https://lian.example.com --email you@example.com --password '...'

# Or via environment variable
export LIAN_CLOUD_WEB_URL="https://lian.example.com"
lian cloud login --email you@example.com --password '...'
```

- **Resolution rules** (shared helper in `lian-core` / `liand` and `app/src/store/cloud.ts`):
  1. Normalize `<CLOUD_WEB_URL>` (strip trailing `/`; require `https://` unless host is `localhost` / `127.0.0.1`).
  2. `GET <url>/api/lian-config.json` (fallback `/.well-known/lian-cloud.json`, timeout 5s).
  3. Validate `mode == "cloud"` and non-empty `supabase_url` (`https://`) + `supabase_anon_key`.
  4. Persist `cloud_web_url` alongside `supabase_url` & `anon_key` in local session/config so subsequent `lian cloud sync` or app restarts remember the deployment origin.
- **Desktop Cloud Drawer & Mobile Companion**:
  - Primary login input asks for **Cloud Web URL** + Email + Password (fetches config automatically); an expandable **"Manual Supabase Project"** toggle preserves direct `supabase_url` + `anon_key` entry for self-hosted setups without a Web frontend.
- **`liand` Built-in Local Web Hosting**:
  - `liand` serves static Web assets from `LIAN_WEB_DIR` (falling back to `<data_dir>/web/` or `<exe_dir>/web/`) on `GET /` and `GET /assets/*` with SPA fallback to `index.html` for non-`/v1/*` and non-`/api/*` routes.
  - `lian ui --web` opens `http://127.0.0.1:<port>/` in the default browser.

---

## 9. Internationalization (i18n) Architecture (M6.1)

Lian uses **Native Shell's built-in `nsh/i18n`** for reactive, type-safe UI localization and lightweight canonical-preserving localization on the Rust side.

### 9.1 NSH App (`app/locales/` + `nsh/i18n`)
- **Translation bundles**:
  - `app/locales/en.json` (source of truth; English)
  - `app/locales/zh-CN.json` (Simplified Chinese; natural developer terminology per `nsh-design-guides` i18n rules)
- **Type-safe keys**: `nsh check` generates `.nsh/types/nsh/translations.d.ts` from `app/locales/`, enforcing valid keys and `%{param}` interpolations at compile time.
- **Reactive switching**:
  - `t("dashboard.waiting_count", { count })` subscribes to NSH's reactive locale signal.
  - Calling `setLocale("zh-CN" | "en" | null)` (`null` = follow OS locale) updates **Tray menu, Tray Popup, Floating HUD, Dashboard, Web, and Mobile** instantaneously without restarting or losing state.
  - Locale preference is persisted in `Storage` (`lian:locale`) and exposed via a clean **Language Switcher** (`System / English / 简体中文`) in Dashboard Settings/Header, Cloud Auth screen, and Mobile Nodes/Settings tab.
- **Formatting conventions**:
  - Status badges (`Running / 运行中`, `Waiting / 等待输入`, `Done / 已完成`, `Failed / 失败`, `Idle / 空闲`), relative timestamps (`12s ago / 12秒前`), and error/empty-state copy all resolve through `t(...)`.
  - Keep technical identifiers (`@hostname`, `claude-code`, `codex`, `orca`, CLI commands) untranslated.

### 9.2 Rust Daemon & CLI (`liand` + `lian-cli`)
- **Machine-facing protocol stays strictly canonical English**: `TaskStatus` JSON strings (`running`, `waiting_input`, ...), `lian status --json`, `lian watch --ndjson`, and `lian mcp` tool schemas/responses are **never** localized so AI agents and scripts remain deterministic.
- **Human-facing surfaces**: OS desktop notifications (`crates/liand/src/notify.rs`) and interactive CLI help/table summaries respect `LIAN_LANG` / `LC_ALL` / `LANG` via a zero-dependency static lookup table (`en` / `zh-CN`).

---

## 10. Auto-Update Architecture (M6.2)

Lian separates updates cleanly across its two runtime layers while sharing cryptographic verification (Ed25519).

### 10.1 Layer 1: Native Shell App UI (`nsh/updater`)
- Configured in `app/nsh.json`:
  ```json
  {
    "updater": {
      "url": "https://releases.example.com/lian/app/latest.json",
      "publicKey": "<ed25519-public-key>",
      "channels": {
        "beta": "https://releases.example.com/lian/app/beta.json"
      }
    }
  }
  ```
  (Alternatively `{ "updater": { "github": "<owner>/lian" } }` for zero-infrastructure GitHub Releases hosting.)
- **Manifest signing**: Generated in CI via `nsh update-manifest <archives...> --notes CHANGELOG.md --key $NSH_UPDATE_KEY` (offline Ed25519 keypair created once via `nsh keygen`).
- **Platform UX**:
  - **Desktop (Windows / Linux / macOS)**:
    - Startup silent check (throttled to once per 6h) via `checkForUpdate({ locale })`.
    - Non-intrusive update pill/banner in Dashboard header (`Update v0.x.y available`) with download progress (`downloadUpdate(onProgress)`), **"Install on Quit"** (`installOnQuit`), and **"Restart & Update"** (`installAndRestart`).
    - Manual **"Check for Updates…"** item in System Tray menu & Dashboard Settings (`promptForUpdate({ quiet: false, locale })`).
    - Optional `.nshpkg` OTA UI-only hotfixes (`checkForPackage` / `downloadPackage` / `restartToPackage`) for rapid UI fixes without re-downloading native binaries.
  - **Mobile (iOS / Android)**:
    - When `checkForUpdate()` returns `{ canInstall: false, url }`, show an in-app update banner linking to the store/APK release URL (`openUrl(url)`), plus optional `.nshpkg` OTA UI updates.
  - **Web (Cloud Mode)**:
    - Compare `app_version` from `/api/lian-config.json` against the running bundle's build version on focus/periodic poll; show a subtle **"New version deployed — Reload"** banner when newer.

### 10.2 Layer 2: Rust Daemon & CLI Self-Update (`lian upgrade`)
- Expose `GET /v1/system/version` on `liand` returning `{ version, target_triple, git_sha, web_bundle_version }`. Desktop UI warns if `liand` lags behind the UI protocol version.
- Add `lian upgrade [--check] [--version <tag>] [--channel stable|beta]` in `lian-cli`:
  1. Fetch `<release_base>/daemon/latest.json` + Ed25519 detached signature (`latest.json.sig`), verify using the embedded Ed25519 public key (reusing `ed25519-dalek` already in `Cargo.toml`).
  2. Download the platform archive (`lian-<tag>-<target>.tar.gz` or `.zip`), verify SHA-256 digest against the signed manifest.
  3. Gracefully stop `liand` (`POST /v1/system/shutdown` or PID signal), atomically swap `liand` + `lian` binaries (on Windows: rename running `.exe` to `.old.exe` before moving new binaries into place, clean `.old.exe` on next startup), restart `liand`, and verify `GET /v1/health`.

---

## 11. Packaging, Deployment & CI/CD Architecture (M7)

### 11.1 Release Artifacts Matrix

| Artifact | Build Command | Output Formats | Distribution |
| :--- | :--- | :--- | :--- |
| **Daemon + CLI (`liand`, `lian`)** | `cargo build --release --workspace --target <target>` | `lian-<tag>-<target>.tar.gz` / `.zip`, containing `web/` and plugins; Linux x86-64/ARM64, Windows x86-64, macOS Intel/ARM64 | GitHub Releases + per-archive `.sha256` + `daemon-manifest.json` (optional `.sig`) |
| **Desktop App (`app/`)** | `nsh package --target <os>` | Versioned NSH Windows `.zip`, Linux `.tar.gz`, universal macOS app update archive | GitHub Releases + `.sha256` |
| **Mobile Apps (`app/`)** | `nsh package --target android\|ios` | Android APK (debug signing by default or configured keystore); iOS signed IPA when configured, otherwise explicitly unsigned device-app ZIP | GitHub Releases + `.sha256`; store upload is separate |
| **Cloud Web (`app/`)** | `nsh package --target web` | Static site (`index.html`, hashed WASM/JS/CSS) + generated `/api/lian-config.json` & `/.well-known/lian-cloud.json` | Cloudflare Pages / Vercel / Self-hosted Docker (`deploy/Dockerfile`) |
| **Database Schema** | `supabase db push --remote --yes` | Versioned SQL migrations in `supabase/migrations/` | Supabase Cloud via CI |

### 11.2 CI/CD Workflows (`.github/workflows/`)

1. **`ci.yml` (Every PR & Push to `main`)**:
   - **Rust matrix (`ubuntu-latest`, `windows-latest`)**: `cargo check --workspace`, `cargo build --workspace`, targeted smoke tests.
   - **NSH App (`ubuntu-latest`)**: install pinned `nsh` CLI, run `cd app && nsh check && nsh build && nsh test && nsh package --target web`.
   - **Guardrail check**: fail CI if any hardcoded personal Supabase project URL (`*.supabase.co` outside tests/docs) or secret key (`service_role`, `sb_secret_`) is committed.

2. **`release.yml` (Triggered on Git Tag `v*.*.*` or manual `workflow_dispatch` with a required `tag`)**:
   - **Job 1 — Build Rust binaries** across `ubuntu-latest` (`x86_64`), `ubuntu-24.04-arm` (`aarch64`), `windows-latest` (`x86_64`), and `macos-15-intel` (native `x86_64` + cross-compiled `aarch64`), package archives with `web/` bundle for Local Web mode, compute SHA-256 for release archives. The publish job generates `daemon-manifest.json` and optionally signs it with `LIAN_RELEASE_SIGNING_KEY`. Keep both Darwin targets, key Rust caches by target, and do not execute ARM binaries on Intel hosts.
   - **Job 2 — Package NSH apps** (`windows`, `linux`, `macos`, `web`, `android`, `ios`). Android builds on Ubuntu with JDK 21 and the Android SDK; iOS builds on Intel macOS with Xcode. NSH v0.8.1's Intel iOS component omits the device runner, so the iOS job downloads the same-version ARM64 component, verifies its SHA-256 checksum and ARM64 runner, and sets `NSH_RUNTIME` to its runtime directory. The TSX packager copies the prebuilt iOS device binary without running it or attempting an optional Cargo runner build. Revisit this compatibility workaround when updating NSH or adding app-owned Rust extensions. Mobile jobs run without signing secrets: Android is debug-signed, while iOS publishes an unsigned device `.app` ZIP that is not directly installable. Full signing configuration enables release-key APKs / signed IPAs; partial configuration fails. Secret names and provisioning requirements are documented in `docs/agent-install.md`. Release installs pin `NSH_VERSION=v0.8.1`. macOS uses `macos-15-intel` with both Darwin Rust targets installed and `NSH_RUNTIME` unset, then runs `nsh package --target macos --arch universal` to build/merge Intel and ARM runners; it does not depend on an ARM-hosted runner or a downloaded ARM runtime.
   - **Job 3 — Generate Signed Update Manifest & Publish**: collect versioned daemon/desktop archives, Android APKs, iOS IPA/unsigned ZIPs, and SHA-256 sidecars; generate the daemon manifest and optional signature; publish these plus `install.sh`, `install.ps1`, and `install.md` to GitHub Releases.
   - Manual runs use the required `tag` for archive names, manifest version/download URLs, and the GitHub Release tag; newly created tags point to the triggering commit. Windows installs NSH into the runner's temporary directory, exports its actual `bin/` via `GITHUB_PATH`, and verifies `nsh --version` in a separate step before packaging.

3. **`deploy-cloud-web.yml` (Triggered on Git Tag `v*.*.*` or manual `workflow_dispatch`)**:
   - Checks configuration before installing tools or building. Cloudflare Pages and Vercel both require `LIAN_SUPABASE_URL` + `LIAN_SUPABASE_ANON_KEY`; Cloudflare additionally requires `CLOUDFLARE_API_TOKEN` + `CLOUDFLARE_ACCOUNT_ID` + `CLOUDFLARE_PAGES_PROJECT`, and Vercel requires `VERCEL_TOKEN` + `VERCEL_ORG_ID` + `VERCEL_PROJECT_ID`. Each unconfigured target is skipped.
   - GHCR publishing is opt-in via repository variable `ENABLE_GHCR_PUBLISH=true` and does not require Supabase build-time configuration; the container injects configuration at runtime. If no target is enabled, skips installation, build, and deployment with a notice.
   - Cloudflare requires an existing **Pages** project (not a Worker) in `CLOUDFLARE_ACCOUNT_ID`, with its exact name in `CLOUDFLARE_PAGES_PROJECT` and an API token scoped to that account with Pages Edit permission. The workflow does not provision projects. For a new Direct Upload project, export the three Cloudflare variables above and run `npx --yes wrangler@4.172.1 pages project create "$CLOUDFLARE_PAGES_PROJECT" --production-branch main` once before deploying; for an existing project, correct the account/project secrets instead.
   - Runs `cd app && nsh package --target web`.
   - Writes `app/.nsh/out/Lian/api/lian-config.json` and `app/.nsh/out/Lian/.well-known/lian-cloud.json` from repository/environment variables (`LIAN_SUPABASE_URL`, `LIAN_SUPABASE_ANON_KEY`, `LIAN_DEFAULT_LOCALE`, tag version) with `"mode": "cloud"`.
   - Writes static host CSP & CORS headers (`_headers` for Cloudflare Pages / `vercel.json` for Vercel):
     - `Content-Security-Policy: default-src 'self'; script-src 'self' 'wasm-unsafe-eval' blob: 'unsafe-inline'; connect-src 'self' https://*.supabase.co wss://*.supabase.co; img-src 'self' blob: data:;`
     - `Access-Control-Allow-Origin: *` on `/api/lian-config.json` and `/.well-known/lian-cloud.json`.
   - Deploys `app/.nsh/out/Lian/` to Cloudflare Pages (Wrangler `4.172.1`) / Vercel (or pushes `ghcr.io/<owner>/lian-cloud-web` Docker image).

4. **`deploy-supabase.yml` (Triggered on Git Tag `v*.*.*` or manual `workflow_dispatch`)**:
   - Uses scoped `SUPABASE_ACCESS_TOKEN` + `SUPABASE_DB_PASSWORD` + `SUPABASE_PROJECT_REF`; if any is missing, skips checkout, CLI installation, and deployment with a notice.
   - Pins Supabase CLI `3.5.0` via `supabase/setup-cli@v3`. Runs `supabase link --project-ref "$SUPABASE_PROJECT_REF" --yes`, `supabase db push --remote --yes`, and nonblocking `supabase db advisors --remote`. CLI v3 targets local databases by default, so hosted commands must explicitly select `--remote`; unattended hosted writes also require `--yes`.

### 11.3 One-Command Self-Hosted Cloud Web (`deploy/Dockerfile`)
- Multi-stage `nginx:alpine` container packaging `nsh package --target web` output + an entrypoint script (`docker-entrypoint.d/40-lian-config.sh`) that renders `/api/lian-config.json` and `/.well-known/lian-cloud.json` from `LIAN_SUPABASE_URL` and `LIAN_SUPABASE_ANON_KEY` at container boot:
  ```bash
  docker run -p 8080:80 \
    -e LIAN_SUPABASE_URL="https://<project>.supabase.co" \
    -e LIAN_SUPABASE_ANON_KEY="sb_publishable_..." \
    ghcr.io/<owner>/lian-cloud-web:latest
  ```
- Any machine can then onboard with a single command:
  ```bash
  lian cloud login --web-url https://lian.yourdomain.com --email you@example.com
  ```

### 11.4 Guided Installation & Onboarding (Humans + AI Agents)

Lian ships dual-audience installers designed for **both human developers and autonomous AI Agents** (Claude Code, Codex, Orca):

1. **Cross-Platform Guided Installers (`scripts/install.sh`, `scripts/install.ps1`)**:
   - **GitHub Raw is the canonical entrypoint**: download and review `https://raw.githubusercontent.com/junjiepro/lian/main/scripts/install.sh` or `https://raw.githubusercontent.com/junjiepro/lian/main/scripts/install.ps1`, then execute locally. No Cloud Web deployment or Git checkout is required.
   - **Cloud Web and Release copies**: packaging copies the scripts and `docs/agent-install.md` to `/install.sh`, `/install.ps1`, and `/install.md`; releases attach the same three files. Deployments do not automatically stamp repository or Cloud Web constants. The built-in release repository is `junjiepro/lian`; the default Cloud Web URL is empty.
   - **Install sources**:
     - Release mode is the normal default. `--repo` / `-Repo` overrides `LIAN_RELEASE_REPO`, which overrides `junjiepro/lian`. Resolve `latest` to a single tag, download `lian-<tag>-<target>.tar.gz` / `.zip` plus its `.sha256`, and abort on missing/invalid/mismatched digests before installing binaries. Install into `~/.local/bin` (Linux/macOS) or `%LOCALAPPDATA%\Lian\bin` (Windows), and copy plugins/Web assets into the data directory.
     - Local source mode requires `--from-source` / `-FromSource`, including when running inside a checkout. It compiles release `liand` + `lian` and installs into the same paths. Native desktop and mobile apps are separate downloads, not an installer `--with-desktop` feature.
   - **Auto-Detection & Guided Onboarding**:
     - Detect `claude`, `codex`, `orca`, `docker`, and `nsh`. Interactive mode prompts for hooks, daemon start, and login autostart. The Cloud Web URL is an optional onboarding hint, not automatic sign-in.
     - Non-interactive JSON mode describes `platform`, `install_source`, `paths`, `detected`, `configured`, `endpoints`, and `next_commands`. Dry-run output is a plan; `configured.daemon_running` records the start attempt, not verified readiness. Verify afterward with `lian doctor --json` and `lian status --json`.
2. **Agent Onboarding Runbook (`docs/agent-install.md`)**:
   - Public raw entrypoint: `https://raw.githubusercontent.com/junjiepro/lian/main/docs/agent-install.md`. The runbook covers reviewed downloads, release/source selection, non-interactive installation, verification, optional hooks/cloud, separate desktop/mobile apps, and mobile signing requirements. Release and Cloud Web copies are named `install.md`.
3. **Self-Diagnostics (`lian doctor [--json]`)**:
   - Implemented diagnostic command; pair its report with live task/status checks instead of treating process spawn or installer dry-run output as a health guarantee.
