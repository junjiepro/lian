# Lian (涟) — Agile Milestone & Task Breakdown

> Workflow:
> - **`[Lead]`** = `claude code + gemini-4-neno-cc-format` (Architecture, UI Design, NSH Design System, Review)
> - **`[Impl]`** = `claude code + gpt-6.1-sol` (Implementation, Runnable Delivery)
>
> Rule: **Runnable-first, high-performance-first, NO over-testing.** Every task defines a minimal runnable check.
>
> **Release target: full `v0.1.1`.** All milestones, V2/V3 phases, and Waves in this roadmap contribute to this single release; their numbers identify work stages, not application versions. Do not bump versions between Waves. Current `0.1.1` metadata, completed milestones, and local archive acceptance do not mean the roadmap is complete or a full release has been published. The full `v0.1.1` is ready only after **every roadmap item is completed and accepted**.

---

## Milestone 0: Core Data Loop (Runnable Daemon + CLI)
**Goal**: Start `liand`, push/query tasks with `lian` CLI, stream live updates over WebSocket.

- [x] **M0.1 `[Impl]` Rust Workspace & `lian-core` Schema**
  - Files: `Cargo.toml`, `crates/lian-core/Cargo.toml`, `crates/lian-core/src/{lib,task,board,source,rpc}.rs`
  - Implement `TaskItem`, `TaskStatus`, `TaskSeverity`, `MetricKv`, `BoardConfig`, `WidgetBinding`, `ViewLevel`, and WS frame enums matching `docs/architecture.md`.
  - Check: `cargo check --workspace` passes cleanly.

- [x] **M0.2 `[Impl]` `liand` Minimal Daemon (In-Memory Bus + SQLite + HTTP/WS)**
  - Files: `crates/liand/Cargo.toml`, `crates/liand/src/{main,state,db,api}.rs`
  - Stack: `tokio`, `axum` (HTTP + WS), `rusqlite` (bundled, WAL mode), `dashmap`, `serde_json`.
  - Write `<data_dir>/daemon.json` (`port`, `token`, `pid`, `node_id`).
  - Expose `/v1/health`, `/v1/tasks`, `/v1/tasks/emit`, `/v1/boards`, `/v1/ws`.
  - Check: Run `cargo run -p liand`, verify `GET /v1/health` returns `200 OK`.

- [x] **M0.3 `[Impl]` `lian` CLI (Human + Agent JSON/NDJSON)**
  - Files: `crates/lian-cli/Cargo.toml`, `crates/lian-cli/src/main.rs`
  - Subcommands: `lian status [--json] [--waiting]`, `lian emit ...`, `lian watch [--ndjson]`, `lian daemon status`.
  - Check: Emit a task via `lian emit`, see it live in `lian watch` and `lian status --json`.

---

## Milestone 1: Primary Phase 1 MVP (Windows + Linux, CLI + Claude Code + Codex + Orca + NSH UI)
**Goal**: Daily-usable Lian monitoring Claude Code, Codex, Orca, and CLI sources (`docker info`, `top`/sysinfo) across Tray, Floating HUD, Standalone Dashboard, and TUI.

### Backend Collectors (`liand` + `lian-cli`)
- [x] **M1.1 `[Impl]` CLI Collector & Builtin `sysinfo` Collector**
  - Files: `crates/liand/src/collectors/{mod,cli,sysinfo_col}.rs`, `plugins/git-status.toml`
  - Support `poll` (with timeout + `json`/`docker_info`/`lines`/`raw` parsers), `stream`, and `builtin:sysinfo` (CPU, RAM, top processes).
  - Pre-bundle working configs for `docker info --format '{{json .}}'` and `sysinfo` (with declarative `plugins/git-status.toml`).
  - Check: Start `liand`, `lian status` shows live `sysinfo` and `docker info` (or graceful error state if Docker isn't running).

- [x] **M1.2 `[Impl]` Claude Code Collector (Hooks + Session Fallback)**
  - Files: `crates/liand/src/collectors/claude_code.rs`, `crates/lian-cli/src/main.rs`
  - Implement `lian hook claude-code` (reads stdin JSON, posts to `liand` `/v1/hooks/claude-code` with <250ms timeout, exits 0 even if daemon offline).
  - Map `SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `Notification`, `Stop`, `SessionEnd` to `TaskItem`.
  - Add passive scanner for `~/.claude/sessions/` + PID liveness cleanup.
  - Add `lian setup claude-code` to non-destructively merge hook entries into `~/.claude/settings.json`.
  - Check: Pipe sample Claude hook JSON into `lian hook claude-code` → appears immediately in `lian status --waiting`.

- [x] **M1.3 `[Impl]` Codex Collector (Notify Hook + Session Watcher)**
  - Files: `crates/liand/src/collectors/codex.rs`
  - Implement `lian hook codex` + lightweight watcher for `~/.codex/sessions/` JSONL updates + stale TTL.
  - Add `lian setup codex` helper.
  - Check: Sample Codex hook payload / JSONL event produces normalized `agent.session` `TaskItem`.

- [x] **M1.4 `[Impl]` Orca Passive Adapter & Parent-Child Deduplication**
  - Files: `crates/liand/src/collectors/orca.rs`, `crates/liand/src/state.rs`
  - Inspect `~/.orca/` read-only (`agent-session-domain.db` WAL mtime-gated query). Gracefully degrade if Orca isn't installed or schema differs.
  - Link child Claude Code / Codex tasks via `parent_id` when `adopted_native_id` matches an Orca session.
  - Check: Run on a machine with Orca running → Orca workspace/sessions show up cleanly with child agent sessions nested, not duplicated.

### NSH Design System & Multi-Surface UI (`app/`)
- [x] **M1.5 `[Lead]` NSH App Init, Design System (`app/src/ui/`) & UI Spec**
  - Follow `.claude/skills/nsh` and `.claude/skills/nsh-design-guides`.
  - Initialize `app/` (`nsh.json`, `theme.json`, `tsconfig.json`, `App.tsx`) with `singleInstance: true` and `nsh/desktop` window modes.
  - Define semantic theme tokens (light/dark + status semantic tokens: `status-running`, `status-waiting`, `status-ok`, `status-failed`, `status-idle`) and core styled components (`Button`, `StatusBadge`, `StatusDot`, `BoardTabs`).
  - Define visual architecture for: **Tray Popup**, **Floating HUD (轻量浮窗)**, **Dashboard (多 Board + Badge/Compact/Detail)**, and **TUI/Web**.
  - Check: `nsh check` passes cleanly.

- [x] **M1.6 `[Impl]` Reactive `liand` Store + 3 Desktop Surfaces + TUI/Web**
  - Files: `app/src/store/{types,daemon}.ts`, `app/src/windows/{TrayPopup,FloatingHud,Dashboard}.tsx`, `app/src/widgets/TaskViews.tsx`
  - Connect to `liand` WebSocket with auto-reconnect.
  - Implement:
    1. Multi-Board switching & live widget `Badge / Compact / Detail` granularity switcher persisted to `liand`.
    2. **Tray icon + Quick Popup** (`Tray.set`).
    3. **Floating HUD** (`Window kind="panel" level="floating" activate={false}`) + `Ctrl+Alt+L` global shortcut.
    4. **Standalone Dashboard** (`Window kind="normal"`) with Inspector & Sources/Plugin drawer.
    5. **TUI & Web** compatible universal shell.
  - Check: `nsh check`, `nsh build`, `nsh test`, and `nsh package --target web` pass cleanly.

---

## Milestone 2: Plugin Management & First Interactions
- [x] **M2.1 `[Lead + Impl]` L1 Declarative Plugin Manager UI & CLI** (`lian plugin list/install/enable/disable/remove`, GUI plugin settings in Sources & Plugins drawer).
- [x] **M2.2 `[Impl]` L2 External stdio JSON-RPC Plugin Host** (crash-isolated subprocess host supporting `lian.init`, `lian.refresh`, `lian.action` -> `task.upsert` / `task.remove`, plus reference `plugins/demo-rpc.toml` + `demo-rpc.mjs`).
- [x] **M2.3 `[Impl]` Interactive Actions** (`lian action <task> <action>` + UI buttons for `focus`, `rerun`, `mute`, `dismiss`, and L2 `plugin_rpc` actions; OS desktop notification on `WaitingInput` with 30s cooldown & mute).
- [x] **M2.4 `[Impl]` `lian mcp` Server** (stdio MCP JSON-RPC 2.0 server exposing `lian_list_tasks`, `lian_waiting_tasks`, `lian_emit_task`, `lian_list_nodes`, `lian_invoke_action` to Claude Code / Codex / Orca).

---

## Milestone 3: Multi-Machine Direct Mesh (No Login Required)
- [x] **M3.1 `[Lead + Impl]` Ed25519 Node Pairing & Peer Transport** (persistent Ed25519 keypair, `/v1/peer/ws` challenge-response auth, pinned pubkeys, Direct LAN/Tailscale WS, managed `ssh -N -L` tunnel, UDP 47292 LAN discovery, `lian node` CLI + Nodes & Mesh UI drawer).
- [x] **M3.2 `[Impl]` Cross-Node Boards & Remote Board Viewer** (mix tasks from local + remote nodes with `@hostname` chips & node filter pills, inspect remote node boards via `/v1/nodes/{id}/boards`, live-enforced `read / action / admin` permission tiers on remote actions).

---

## Milestone 4: Supabase Cloud Sync + Web + Mobile (iOS / Android)
- [x] **M4.1 `[Lead + Impl]` Supabase Schema (RLS) & `liand` Cloud Bridge** (Control Plane in Postgres with strict per-user RLS in `supabase/migrations/20261209000001_lian_cloud_schema.sql`, Live Data Plane via Supabase Realtime Broadcast + durable action queue + two-way board sync; `raw` output excluded by default; bring-your-own Supabase URL & publishable key).
- [x] **M4.2 `[Impl]` Mandatory-Login Web App** (NSH Web build with `CloudAuthScreen` mandatory login gate, Desktop optional `CloudDrawer`, real-time multi-node board/task sync & remote action dispatch).
- [x] **M4.3 `[Impl]` iOS / Android Companion** (NSH mobile companion `MobileCompanion` with safe-area layout, native `TabBar` / `BackHandler` / `Haptics`, `lian_push_devices` registration, and `WaitingInput` push/local notifications + app badge sync).

---

## Milestone 5: Dual-Mode Web (Local Optional-Login + Cloud Mandatory-Login) & Config Discovery
**Goal**: Ship one Web bundle supporting both zero-login local `liand` Web hosting and mandatory-login Cloud Platform hosting, plus zero-friction `--web-url` config discovery for CLI, Desktop, and Mobile.

- [x] **M5.1 `[Lead + Impl]` Config Discovery Contract & `liand` Local Web Server**
  - Files: `crates/lian-core/src/cloud.rs`, `crates/liand/src/api.rs`, `crates/liand/src/main.rs`, `crates/liand/src/cloud.rs`
  - Add `LianWebConfig` schema (`mode: "local" | "cloud"`, `supabase_url`, `supabase_anon_key`, `daemon_http_url`, `daemon_ws_url`, `app_version`, `default_locale`).
  - Expose `GET /api/lian-config.json` on `liand` returning `mode: "local"` with CORS headers, and optionally serve static NSH Web bundle from `LIAN_WEB_DIR` / `<data_dir>/web/` with SPA fallback (`index.html`).
  - Add `web_url: Option<String>` support to `CloudAuthRequest` + discovery resolver (`GET <web_url>/api/lian-config.json` with `/.well-known/lian-cloud.json` fallback).
  - Check: `curl http://127.0.0.1:47291/api/lian-config.json` returns `mode: "local"`; opening `http://127.0.0.1:47291/` serves the Web UI with zero login.

- [x] **M5.2 `[Impl]` CLI `--web-url` Auto-Discovery (`lian cloud login/signup`) & `lian ui --web`**
  - Files: `crates/lian-cli/src/main.rs`
  - Support `lian cloud login --web-url <CLOUD_WEB_URL> --email ... --password ...` (and `LIAN_CLOUD_WEB_URL` env var) + `lian cloud signup --web-url ...` + `lian ui --web`.
  - Validate `mode == "cloud"`, HTTPS (except localhost), and non-empty `supabase_url` + `supabase_anon_key`.
  - Check: Serve a mock `/api/lian-config.json` locally and verify `lian cloud login --web-url http://127.0.0.1:<port>` resolves Supabase credentials automatically.

- [x] **M5.3 `[Impl]` Dual-Mode Web Runtime Detection & Cloud-URL Login UX (`app/`)**
  - Files: `app/src/store/webConfig.ts`, `app/src/store/cloud.ts`, `app/src/store/daemon.ts`, `app/src/windows/CloudAuthScreen.tsx`, `app/src/windows/Dashboard.tsx`, `app/App.tsx`, `app/App.test.tsx`
  - On Web boot, probe `/api/lian-config.json`:
    - `mode: "local"` → boot zero-login Local Mode connected to `liand` WS (with optional Cloud drawer).
    - `mode: "cloud"` → enforce mandatory `CloudAuthScreen` with pre-populated, collapsed Supabase URL & key (Email + Password only).
  - In Desktop Cloud Drawer & Mobile `CloudAuthScreen`, add **Cloud Web URL** auto-discovery field (fetches `/api/lian-config.json`) alongside a collapsible **Manual Supabase Project** fallback.
  - Check: `cd app && nsh check && nsh build && nsh test` with test coverage for Local Web (`mode: "local"`), Cloud Web (`mode: "cloud"` auto-filled), and Mobile `--web-url` discovery.

---

## Milestone 6: Internationalization (i18n) & Auto-Update
**Goal**: First-class English / Simplified Chinese localization across all targets and safe, cryptographically verified self-updates for both NSH apps and Rust binaries.

- [x] **M6.1 `[Lead + Impl]` Internationalization (`nsh/i18n` + Rust Human Surfaces)**
  - Files: `app/locales/{en,zh-CN}.json`, `app/src/ui/Select.tsx`, `app/src/store/locale.ts`, `app/src/windows/{Dashboard,FloatingHud,TrayPopup,CloudAuthScreen,MobileCompanion}.tsx`, `app/src/widgets/TaskViews.tsx`, `crates/liand/src/notify.rs`
  - Extract all UI strings into `app/locales/en.json` and `app/locales/zh-CN.json` (checked by `nsh check` generated `.nsh/types/nsh/translations.d.ts`).
  - Add reactive language switcher (`System / English / 简体中文`) persisted to `Storage`, updating Tray, Floating HUD, Dashboard, Web, and Mobile live without reload.
  - Localize OS desktop notification text in `liand` while keeping `--json` / `--ndjson` / MCP protocol output strictly canonical English.
  - Check: `nsh check && nsh build && nsh test`; switching locale in `App.test.tsx` immediately updates headings/status badges in place.

- [x] **M6.2 `[Lead + Impl]` NSH App Auto-Update (`nsh/updater`) & Web Version Check**
  - Files: `app/nsh.json`, `app/src/store/updater.ts`, `app/src/windows/Dashboard.tsx`, `app/src/windows/MobileCompanion.tsx`, `app/App.tsx`
  - Wire `nsh/updater` (`checkForUpdate`, `downloadUpdate`, `installOnQuit`, `installAndRestart`, `promptForUpdate`) for Desktop with startup silent check, Tray **"Check for Updates…"** action, and non-intrusive Dashboard update banner + progress indicator. Native `latest.json` updates only the running desktop copy, even from a combined install; not daemon/CLI/Web/TUI.
  - Wire store/release link banner for Mobile (`canInstall: false`) and `/api/lian-config.json` `app_version` reload banner for Cloud Web. Terminal idiom skips native GUI feed checks; use packaged `appInfo` for `RUNNING_APP_VERSION`.
  - Check: `nsh check && nsh build && nsh test` with mocked update manifest response.

- [x] **M6.3 `[Impl]` Combined Installation Self-Update (`lian upgrade`)**
  - Files: `crates/liand/src/api.rs`, `crates/lian-cli/src/upgrade.rs`, `crates/lian-cli/src/main.rs`
  - Expose `GET /v1/system/version` and `POST /v1/system/shutdown` on `liand`.
  - Implement `lian upgrade [--check] [--version <tag>]` using canonical `daemon-manifest.json` from default `junjiepro/lian`, with `daemon-latest.json` retained for older clients. Always verify SHA-256; Ed25519 manifest signatures are optional and verified when configured.
  - Replace binaries cross-platform (including Windows `.old.exe` rename), update managed `desktop/`, `tui/`, and `web/`, and restart/health-check `liand` only if previously running. JSON reports `desktop_updated` / `tui_updated`; no GUI restart, plugin merge, or atomic all-components transaction. A separate `LIAN_UI_BIN` copy is not managed.
  - Document safest use: exit TUI, tray **Quit** desktop, upgrade, verify, and reopen. Same-version upgrades do not repair missing bundles; reinstall the current combined package.
  - Check: `cargo check --workspace`; `lian upgrade --check` against a local signed manifest verifies signature & reports update status cleanly.

- [x] **M6.4 `[Lead + Impl]` Unified / Cooperating Updater** *(Completed in V2-P4.1)*
  - Coordinated `lian upgrade` with OS service managers (`systemd --user`, macOS `launchctl bootstrap/bootout`, Windows Scheduled Task), separate desktop/TUI copies, bundled `plugins/` + `spaces/` non-destructive updates, and restarted daemon version verification. Native-only assets and NSH `latest.json` remain preserved for existing standalone desktop installs.

---

## Milestone 7: Packaging, Deployment & CI/CD
**Goal**: Automated cross-platform builds, checksum-verified releases with optional signatures, one-command self-hosted Cloud Web container, and zero-touch Cloudflare Pages / Vercel / Supabase deployments.

- [x] **M7.1 `[Impl]` Self-Hosted Cloud Web Deployment Pack (`deploy/`)**
  - Files: `deploy/Dockerfile`, `deploy/docker-compose.yml`, `deploy/nginx.conf`, `deploy/40-lian-config.sh`, `deploy/vercel.json`, `deploy/_headers`, `scripts/generate-web-config.mjs`
  - Build static NSH Web bundle and inject `/api/lian-config.json` + `/.well-known/lian-cloud.json` from env vars (`LIAN_SUPABASE_URL`, `LIAN_SUPABASE_ANON_KEY`, `LIAN_APP_VERSION`) with required WASM CSP & CORS headers.
  - Check: Run `scripts/generate-web-config.mjs` on `app/.nsh/out/Lian` and verify `/api/lian-config.json` + `/.well-known/lian-cloud.json` output.

- [x] **M7.2 `[Impl]` GitHub Actions CI & Release Workflows (`.github/workflows/`)**
  - Files: `.github/workflows/ci.yml`, `.github/workflows/release.yml`, `.github/workflows/deploy-cloud-web.yml`, `.github/workflows/deploy-supabase.yml`
  - `ci.yml`: Linux + Windows Rust checks, real native desktop/TUI packaging + combined archive/launcher smoke (Windows PowerShell 5.1/7 and native GUI), NSH v0.9.0 `check / build / test / package --target web`, secret/hardcoded-URL guardrail.
  - `release.yml`: Tag-triggered (`v*.*.*`) or manual (required `tag`) builds for five combined targets: Linux x86-64/ARM64, Windows x86-64, and macOS Intel/ARM64. Bundle `liand` + `lian`, plugins, `web/`, `desktop/Lian/` (macOS `Lian.app`), and `tui/Lian/lian-tui[.exe]` with full adjacent NSH metadata/bytecode/resources. Windows combined output is `.zip`, others `.tar.gz`; never flatten Windows `Lian.exe` beside `lian.exe`. TUI `.tar.gz` intermediates (even Windows) are Actions artifacts only, not standalone user release attachments.
  - Keep versioned native-only desktop archives as technical secondary assets for NSH `latest.json`/manual use; recommend one combined installer. Require complete combined/native inventories plus Android APK and iOS signed IPA or explicitly unsigned development ZIP. Stamp app/Cargo version from the tag on release runners; publish per-file SHA-256 sidecars, separate NSH `latest.json`, canonical `daemon-manifest.json` and `daemon-latest.json` alias with optional signatures, and installation scripts/runbook. Store upload is separate.
  - Pin NSH `v0.9.0`. Use `macos-15-intel` with both Darwin Rust targets for native Intel/cross-compiled Apple Silicon, universal desktop, and target-specific TUI; no ARM-hosted runner required. Android uses installed runtime components with Android SDK/JDK. Intel iOS uses Xcode and a checksum-verified same-version ARM64 device runtime through `NSH_RUNTIME`; revalidate runtime assumptions when changing NSH or adding Rust extensions. Signing secret names and provisioning requirements remain in `docs/agent-install.md`; partial configuration fails rather than silently downgrading.
  - `deploy-cloud-web.yml`: Trigger on tags (`v*.*.*`) or manual dispatch only; build & deploy Cloud Web with env-generated `/api/lian-config.json` to existing Cloudflare Pages (Wrangler `4.172.1`) / Vercel targets or opt-in GHCR. Pages projects must be created beforehand; Workers are not Pages projects. Skip installation, build, and deployment when no target is enabled.
  - `deploy-supabase.yml`: Trigger on tags (`v*.*.*`) or manual dispatch only; pin Supabase CLI `3.5.0`, use scoped-token `supabase db push --remote --yes` + `supabase db advisors --remote`, skipping deployment when any required secret is missing.
  - Check: Validate YAML syntax and run local dry-run scripts (`cargo build --release --workspace` + `cd app && nsh package --target web`).

- [x] **M7.3 `[Lead + Impl]` Guided Installers (Human + AI Agent) & `lian doctor`**
  - Files: `scripts/install.sh`, `scripts/install.ps1`, `docs/agent-install.md`, `crates/lian-cli/src/{main,daemon,ui}.rs`
  - Cross-platform one-liner installers (`curl … | sh` / `irm … | iex`) supporting interactive human onboarding AND `--non-interactive --json` deterministic AI Agent installation (release download + SHA-256 verification, complete `desktop/` and `tui/` copy, explicit `--from-source`, opt-in Claude Code / Codex hooks, `systemd --user` / Windows autostart, optional `--cloud-web-url` guidance). JSON exposes `paths.tui` / `configured.tui_bundle` and TUI `next_commands` when copied; absent legacy TUI does not delete an existing bundle. Preserve reviewed-download alternatives and report missing legacy UI payloads.
  - Daemon startup has bounded launcher/health waits. `lian ui` defaults to native, `--web` explicitly opens the browser, `--tui` runs foreground in the current terminal with inherited stdio, and `--no-open` prints only. Support `LIAN_UI_BIN` / `LIAN_TUI_BIN` overrides; source mode does not install NSH or auto-build/install desktop/TUI, but manual `nsh package app --target tui --out <out>` is supported in v0.9.0.
  - Document combined/native-only updates and duplicate disk copies: default daemon and app-ID storage are normally shared, Windows/Linux forwarding can leave the old GUI running, and macOS cross-path uniqueness is not guaranteed.
  - Add `lian doctor [--json]` verifying `liand` health, hook wiring, plugins, Local Web bundle, and Cloud sync status.
  - Check: `sh scripts/install.sh --dry-run --non-interactive --json` outputs valid JSON; `lian doctor --json` passes on a live daemon; launch the installed standalone TUI with `lian ui --tui`.

---

# V2 (10K-Star Evolution): Outcome-First Space, Remix Explore & Zero-Waste Core

> **Authoritative Specs (Owned by `[Lead]`)**:
> - Framework, Security, Performance, Space & LCP Protocol: `docs/v2-architecture.md`
> - "Ripple Craft" UI/UX Design System, Tokens, Motion Inventory & O(1) Store: `docs/v2-ui-design.md`
>
> **Execution Split**:
> - **`[Lead]`** (`gemini-4-neon-cc-format`): Architecture specs, data/RPC contracts, NSH design system, UI layouts, milestone acceptance.
> - **`[Impl]`** (`claude code + gpt-6.1-sol`): Scoped implementation strictly matching `docs/v2-architecture.md` & `docs/v2-ui-design.md`.
> - **`[Review]`** (`claude code + gpt-6.1-sol`): Independent security, benchmark, and `nsh-design-guides` finishing verification.

---

## Phase 0: Zero-Trust Security & Zero-Waste Microkernel (`P0` Blocking Gate)
**Goal**: Eliminate the localhost RCE vulnerability, keep the full ordinary `lian hook` warm-invocation median under `1.00ms` (user-approved amendment, 2026-12-22; previously `0.80ms` and earlier `0.7ms`; raw UDS IPC remains `<0.5ms`), cut binary & idle RSS by `>= 50%`, and eliminate all 3s/4s polling/broadcast/SQLite storms.

- [x] **V2-P0.0 `[Lead]` V2 Architecture & "Contact Lightbox" UI Specifications**
  - Files: `PRODUCT.md`, `app/.impeccable/surfaces/app-tsx.md`, `docs/v2-architecture.md`, `docs/v2-ui-design.md`, `docs/roadmap.md`
  - Delivered complete schemas (`ArtifactItem`, `DecisionPrompt`, `AgentTelemetry`, `Space`, `ContextCapsule`), P0 security spec, 100× perf blueprint, locked "Contact Lightbox" visual world & Direction Contract (`seed:de05a466293a17e0`), semantic theme tokens, `src/ui/` + authentic `ToolIcon` contracts, technical-dry Copy Voice Card, Motion Inventory, and O(1) store spec.

- [x] **V2-P0.1 `[Impl]` Localhost RCE Fix, Secret Hardening & Mesh Live Auth** *(Spec: `docs/v2-architecture.md#2`)*
  - Files: `crates/liand/src/{api,db,mesh,cloud,secrets}.rs`, `crates/lian-cli/src/main.rs`, `app/src/store/daemon.ts`
  - Enforce constant-time Bearer Token auth on all `/v1/*` routes and `/v1/ws` (header, `?token=`, or first-frame `Auth`; Local Web uses `HttpOnly; SameSite=Strict` cookie / same-origin bootstrap). Remove `CorsLayer::Any` on `/v1/*`.
  - Enforce `0o600` on `lian.db*` / `daemon.json` (`0o700` on `<data_dir>`), introduce `SecretStore` (OS Keychain primary, `0o600` fallback) for Ed25519 key & Supabase tokens.
  - Re-check `state.trusted_peers` live on every remote mesh action; add local audit ring.
  - Check: `curl -i -H "Origin: https://evil.example" http://127.0.0.1:47291/v1/tasks` returns `401` with no wildcard CORS header; `lian status --json` succeeds with local `daemon.json` token.

- [x] **V2-P0.2 `[Impl]` `lian hook` Pre-Tokio Zero-Copy Fast Path & Release Slimming** *(Spec: `docs/v2-architecture.md#3.1-3.2`)*
  - Files: `Cargo.toml`, `crates/lian-core/Cargo.toml`, `crates/liand/Cargo.toml`, `crates/lian-cli/Cargo.toml`, `crates/lian-cli/src/{main,hook_fast}.rs`, `crates/liand/src/ipc.rs`
  - Add `[profile.release]` (`opt-level = "z"`, `lto = "fat"`, `codegen-units = 1`, `strip = "symbols"`, `panic = "abort"`) and replace `tokio = ["full"]` with minimal per-crate features (remove `tokio` from `lian-core`).
  - Switch `lian-cli` `main()` to sync entrypoint intercepting `hook` before Tokio/Clap/TLS init; forward raw stdin bytes via Unix socket / Named Pipe (fallback raw `TcpStream` HTTP/1.1, proxy-free). Add `.no_proxy()` to local `reqwest::Client`.
  - Check: `cargo build --release --workspace && ./scripts/bench.sh --idle-secs 60`; verify `liand` < 6 MB, `lian` < 3.5 MB, full ordinary CLI warm median < `1.00 ms`, and raw UDS IPC median < `0.5 ms` against running `liand` (Hyperfine or Python subprocess backend).

- [x] **V2-P0.3 `[Impl]` Event-Driven Collectors, Async Batched SQLite & Zero-Copy Tiered WS** *(Spec: `docs/v2-architecture.md#3.3-3.5`)*
  - Files: `crates/liand/src/{state,db,api,cloud,plugins}.rs`, `crates/liand/src/collectors/{mod,sysinfo_col,claude_code,codex,orca,cli}.rs`, `crates/lian-core/src/rpc.rs`, `scripts/bench.sh`
  - Remove sync SQLite writes from `upsert_task`; add dedicated 5s/shutdown batch writer thread + `Db::load_tasks()` startup restore.
  - Remove ticking `age_ms` (`codex.rs`) and volatile `duration_ms` (`cli.rs`) from equality hash; replace directory polling with `notify` watcher + JSONL byte-offset tail + mtime sort + shared `PidLivenessCache`.
  - Overhaul `sysinfo_col.rs` (single persistent `System`, Top-8 `BinaryHeap`, deadband filter, pause when 0 detail subscribers).
  - Fix `.kill_on_drop(true)` (`cli.rs`), `VecDeque` 150ms stream coalescing, `stderr` drain + `CancellationToken` (`plugins.rs`), `Arc<str>` pre-serialized tiered WS broadcast, private `Pong`, `RecvError::Lagged` resync, and `cloud.rs` dirty-set batch sync + RFC3339 parser.
  - Add `scripts/bench.sh` asserting RSS < 10 MB, 0 idle SQLite writes/60s, and 0 idle WS frames/60s.
  - Check: Run `scripts/bench.sh` against release `liand`; all redline assertions pass.

- [x] **V2-P0.4 `[Impl]` Pinned Ed25519 Upgrade Verification & SemVer/Shutdown Fixes** *(Spec: `docs/v2-architecture.md#2.4`)*
  - Files: `crates/lian-cli/src/upgrade.rs`
  - Embed official release pubkey with default-required `.sig` verification (`--allow-unsigned` explicit opt-in), fix SemVer prerelease precedence, poll PID exit on shutdown instead of fixed 450ms sleep.
  - Check: `lian upgrade --check` rejects unsigned/tampered local manifest by default and passes with valid Ed25519 signature.

- [x] **V2-P0.5 `[Review]` Phase 0 Security & Performance Audit**
  - Verify all P0 security tests, `scripts/bench.sh` metrics, zero leaked child processes, and backward-compatible CLI/Web boot.

---

## Phase 1: Outcome-First Models, "Contact Lightbox" UI & 0.1s Deep Focus
**Goal**: Shift Lian from noisy process monitor to a crisp Light & Dark **Contact Lightbox** studio for Outcomes, Decisions, and Contact Pick & Compare, with O(1) reactivity, custom native title bar, Dynamic Lightbox Pill HUD, and instant terminal focus.

- [x] **V2-P1.1 `[Impl]` `ArtifactItem`, `DecisionPrompt`, `AgentTelemetry` Core Contracts & Schema Fix** *(Spec: `docs/v2-architecture.md#4`)*
  - Files: `crates/lian-core/src/{task,plugin,rpc,lib}.rs`, `crates/liand/src/collectors/{claude_code,codex}.rs`, `app/src/store/types.ts`
  - Add backward-compatible `ArtifactItem`, `DecisionPrompt`, `AgentTelemetry`, `TerminalHint` fields to `TaskItem`, plus REST/WS endpoints (`POST /v1/artifacts`, `POST /v1/decisions/:id/resolve`, `GET /v1/tasks/:id/raw`).
  - Fix Rust ↔ TS `PluginInfo` schema mismatch.
  - Parse Claude Code / Codex JSONL incrementally for model, Context %, Token/$Cost, cache hit ratio, git branch, and `TerminalHint`.
  - Check: `cargo check --workspace && cd app && nsh check`; emitting an `Artifact` and `Decision` round-trips cleanly over WS and `lian status --json`.

- [x] **V2-P1.2 `[Impl]` O(1) Normalized Reactive Store (`app/src/store/daemon.ts`)** *(Spec: `docs/v2-ui-design.md#7`)*
  - Files: `app/src/store/daemon.ts`, `app/App.tsx`
  - Refactor flat `tasks` array to `Map<id, Signal<TaskItem>>` + `taskOrder`, precomputed `childrenByParent`, scalar `waitingCount/runningCount/artifactCount` signals for `Tray.set`, unified mutually-exclusive `activePanel` state, single 10s `nowTick` clock, dynamic WS `Subscribe { tier }`, and demand-mounted `FloatingHud`/`TrayPopup`.
  - Check: Emit 100 tasks + rapid single-task updates; confirm OS `Tray.set` does not re-run when counts are stable and narrow-window panels never overlap.

- [x] **V2-P1.3 `[Impl]` "Contact Lightbox" Theme Tokens, Authentic `ToolIcon` & `app/src/ui/` Library** *(Spec: `docs/v2-ui-design.md#2-5`)*
  - Files: `app/theme.json`, `app/src/ui/{Icon,ToolIcon,Button,Tabs,Select,Menu,Tooltip,Overlay,Toast,Field,Surface,ContextMeter,StatusBadge,motion}.tsx`, `app/src/i18n/{en,zh-CN}.json`
  - Implement Contact Lightbox Light (5000K `#FAFAF8` + darkroom `#18191B` rail) & Dark (`#0E0F11` + `#181A1E` proof frames) semantic tokens, Grease-Pencil Cobalt primary, Safelight Amber waiting alerts (zero neon halos, zero violet), Lucide SVG UI icons, authentic full-color local SVG `ToolIcon` marks, full styled `nsh/base` wrappers, `technical-dry` copy voice, and Operate Motion Inventory with `prefers-reduced-motion` support.
  - Check: `cd app && nsh check && nsh build`; zero raw hex colors outside `app/theme.json`; zero direct `nsh/base` imports in `windows/` or `widgets/`.

- [x] **V2-P1.4 `[Impl]` Contact Lightbox Studio, Pick & Compare Strip, Dynamic HUD, `⌘K` Palette & Deep Focus** *(Spec: `docs/v2-ui-design.md#6`, `docs/v2-architecture.md#7.1`)*
  - Files: `crates/liand/src/{focus,actions}.rs`, `app/App.tsx`, `app/src/windows/{Dashboard,FloatingHud,TrayPopup,CommandPalette,MobileCompanion}.tsx`, `app/src/widgets/{ArtifactCard,DecisionCard,DevelopingStrip,CompareBar,TaskViews}.tsx`
  - Enable `titleBar: { style: "hidden" }`, build committed darkroom rail + 3-item top bar + Blocking Decisions pinned above 2-column Artifact Lightbox gallery (top monospace Frame Bar + inline Contact Pick & Compare workspace & strip) + collapsed 32pt bottom Developing Strip + `Sheet` fallback below `1040px`.
  - Build 3-state Dynamic Lightbox Pill `FloatingHud`, `⌘K` Command Palette, adaptive iOS HIG (`44pt`) & Android Material 3 (`48dp`) `MobileCompanion`, global shortcuts (`Ctrl+Alt+N` Deep Focus, `j/k`, `Space` pick, `Enter`, `f`, `h`, `Esc`), and real cross-platform `focus.rs`.
  - Check: Run desktop app in Light & Dark at `1120×740` and `720×480`; press `Ctrl+Alt+N` from HUD to focus a real terminal session.

- [x] **V2-P1.5 `[Review]` Phase 1 UI Craft, `impeccable` Finish & `nsh-design-guides` Review**
  - Verify all 6 gates in `docs/v2-ui-design.md#9` (anti-slop bans, Light/Dark contrast, inline Contact Pick & Compare + Developing Strip, motion/reduced-motion, keyboard-only traversal, and `impeccable-finish-reviewer` + `DESIGN.md` update).

---

## Phase 2: `Space`, `Lian Explore` Remix Ecosystem & `LCP` Interoperable Context
**Goal**: Deliver the 10K-star differentiators — remixable Space micro-apps with capability sandboxing, 10-second local AI Remix, and cross-vendor Context Handoff.

- [x] **V2-P2.1 `[Impl]` `Space` Manifest (`space.toml`), Capability Sandbox & Hot Reload** *(Spec: `docs/v2-architecture.md#2.5,5.1-5.2`)*
  - Files: `crates/lian-core/src/space.rs`, `crates/liand/src/spaces.rs`, `crates/lian-cli/src/main.rs`
  - Load/watch `~/.lian/spaces/*/space.toml`, enforce default-deny `exec` capability sandbox with argv-only execution, map existing boards seamlessly into Spaces, and add `lian space list/validate/export`.
  - Check: Editing a `space.toml` hot-reloads UI within 500ms; an unapproved `exec` command is blocked with explicit permission error.

- [x] **V2-P2.2 `[Impl]` `Lian Explore` Registry, 8 Starter Spaces & 10-Second Local AI Remix** *(Spec: `docs/v2-architecture.md#5.3-5.4`, `docs/v2-ui-design.md#6.2`)*
  - Files: `spaces/` (8 curated starter Spaces), `crates/liand/src/explore.rs`, `app/src/windows/ExploreView.tsx`
  - Ship 8 high-value starter Spaces (`pr-review-studio`, `release-day-desk`, `multi-branch-compare`, `daily-research-brief`, `gpu-training-watch`, `multi-repo-git`, `dev-ports-guard`, `agent-inbox-calm`).
  - Build GitHub-native Explore browser, one-click `Remix` with Permission Review Card, and `AI Remix` modal orchestrating user's local Claude/Codex/OpenCode + `lian space validate` + atomic hot-swap + `.remix.json` lineage.
  - Check: Remix a starter Space from Explore via natural-language AI Remix and verify live hot-reloaded Space renders real artifacts.

- [x] **V2-P2.3 `[Impl]` `LCP` Interoperable Context Capsules, Cross-Agent Handoff & MCP Shared Brain** *(Spec: `docs/v2-architecture.md#6`)*
  - Files: `crates/lian-core/src/context.rs`, `crates/liand/src/context.rs`, `crates/lian-cli/src/mcp.rs`, `app/src/widgets/HandoffMenu.tsx`
  - Implement deterministic `ContextCapsule` distillation (`POST /v1/context/distill`), one-click `Hand off to → [Codex / Claude Code / OpenCode / Clipboard]` (`lian handoff`), and 4 MCP shared-brain tools (`lian_artifact_publish`, `lian_context_read`, `lian_context_pin`, `lian_files_claim`).
  - Check: Distill a Claude Code task into an LCP capsule and hand it off cleanly to Codex (and vice versa) with verified facts & changed files preserved.

- [x] **V2-P2.4 `[Review]` Phase 2 Sandbox Security & Remix E2E Audit**
  - Verify Space capability isolation, AI Remix validation rollback on invalid edits, and cross-agent LCP handoff fidelity.

---

## Phase 3: Silent Protocol Hub, Guardrails & Cell-Native TUI
**Goal**: Eliminate fragile regex parsing via OTLP GenAI, protect users from runaway loops/spend, cover all major coding agents, and deliver a `btop`-grade TUI.

- [x] **V2-P3.1 `[Impl]` Local OTLP GenAI Receiver, Multi-Agent Adapters & `lian wrap`** *(Spec: `docs/v2-architecture.md#7.2`)*
  - Files: `crates/liand/src/otlp.rs`, `crates/liand/src/collectors/{opencode,gemini,cursor,aider}.rs`, `crates/lian-cli/src/wrap.rs`
  - Implement authenticated `/v1/otlp/{traces,metrics}` ingest, passive adapters for OpenCode / Gemini CLI / Cursor / Aider, and `lian wrap -- <cmd>` (auto-surfaces commands running >10s with exit artifact + notification).
  - Check: Run `lian wrap -- sleep 11` and pipe a sample OTLP GenAI JSON span; both update task telemetry and produce clean outcomes.

- [x] **V2-P3.2 `[Impl]` Doom-Loop & Budget/Context Guardrails** *(Spec: `docs/v2-architecture.md#7.3`)*
  - Files: `crates/liand/src/guardrails.rs`
  - Implement sub-ms per-task failure ring (triggers Critical `DecisionPrompt` after 4 identical failing tool signatures in 3 min), ≥85% Context Watermark handoff prompt, and optional USD ceiling alert.
  - Check: Emit 4 identical failing hook events → Guardrail Decision surfaces in HUD & Inbox within 1s.

- [x] **V2-P3.3 `[Impl]` Cell-Native `btop`-Grade TUI & 15-Second Smart Onboarding** *(Spec: `docs/v2-ui-design.md#6.5`)*
  - Files: `app/src/windows/{TerminalDashboard,OnboardingWizard}.tsx`, `app/App.tsx`
  - Build dedicated cell-grid TUI (`j/k`, `Enter`, `f`, `h`, `/`, `1-9`, `?`, `q`, 16-color safe, single/dual pane responsive) and first-run Smart Onboarding wizard auto-detecting local agents/tools.
  - Check: `scripts/tui-smoke.py` passes in 80×24 and 120×36 real PTY; fresh data dir opens Onboarding and wires hooks cleanly.

- [x] **V2-P3.4 `[Review]` Phase 3 Real-World Agent & TUI Review**

---

## Phase 4: Industrial Maturity, Native Distribution & 10K-Star Launch
**Goal**: Zero-friction installation on every major package manager, signed native lifecycle, unified upgrades, and high-conversion showcase launch.

- [x] **V2-P4.1 `[Impl]` Native Service Manager (`lian daemon install`) & Unified Updater (M6.4)** *(Spec: `docs/v2-architecture.md#8`)*
  - Files: `crates/lian-cli/src/{service,upgrade}.rs`, `scripts/{install.sh,install.ps1}`
  - Implement `lian daemon install/uninstall/start/stop/restart/logs` (`systemd --user`, macOS `launchctl bootstrap`, Windows Task Scheduler — completely delete `.vbs`). Unify desktop + CLI/daemon upgrade coordination.
  - Check: `lian daemon install && lian daemon restart && lian doctor --json` succeeds cleanly without fighting OS respawn.

- [x] **V2-P4.2 `[Impl]` Package Managers, Headless Archive & Cross-Platform CI/Signing** *(Spec: `docs/v2-architecture.md#8`)*
  - Files: `.github/workflows/{ci,release}.yml`, `packaging/{homebrew,winget,scoop,aur,nix}/`, `deploy/{Dockerfile,nginx.conf}`
  - Add macOS CI job, Windows ARM64 release target, Headless Server archive (< 9 MB), relaxed NSH semver range, self-contained multi-stage `Dockerfile`, strict Nginx CSP (no `'unsafe-inline'`), and Homebrew / Winget / Scoop / `cargo-binstall` / AUR / Nix manifests.
  - Check: Release workflow dry-run produces combined + headless archives; `Dockerfile` builds standalone.

- [x] **V2-P4.3 `[Lead + Impl]` "Golden 10-Second" README, Benchmark Table & Launch Kit**
  - Files: `README.md`, `docs/benchmarks.md`, `CONTRIBUTING.md`
  - Rewrite `README.md` top fold: one-sentence Outcome-First + Remix positioning, reproducible `scripts/bench.sh` comparison table, and 1-line `brew`/`winget`/`curl` install. **2026-12-17 amendment:** use actual native scenario screenshots in both READMEs; the previous20s/60fps showcase and complete interaction demo are deferred to the later video implementation. Move verbose operational/signing details to `docs/`.
  - Check: New reader understands Lian, sees real benchmark proof, and can install + remix a Space in under 30 seconds.

---

# V3 (10K-Star Hardening, Protocol Bets & Breakout)

> **Authoritative Strategy Spec (Owned by `[Lead]`)**: `docs/v3-strategy.md`
> **Positioning Wedge**: Zero-migration, native **Attention & Proof Inbox** for coding agents and long terminal jobs across **Windows, Linux, macOS, and SSH** (`<10 MB` daemon RSS, zero wrapper/prompt injection).
> **Rule**: Runnable-first, high-performance-first, NO over-testing. Close every P1 trust-boundary and product-truth gap before public launch amplification.

---

## Wave 1 (`v0.1.1` Hardening Gate): Security, Endurance, Real Collectors & UX Truth

### Wave 1A: Zero-Trust Security Hardening
- [x] **V3-W1A.1 `[Impl]` MCP Path-Segment Validation & Atomic Private Upgrade Staging**
  - Files: `crates/lian-cli/src/mcp.rs`, `crates/lian-cli/src/upgrade.rs`
  - Strictly validate and percent-encode `task_id`/`action_id` path segments in MCP HTTP calls (reject `/`, `..`, `\`, whitespace/control chars).
  - Replace predictable `/tmp/lian-upgrade-<pid>` with a `0700` user-private directory under Lian's cache/data dir created via random name + `create_new`; verify and install from the same immutable staging tree.
  - Check: `cargo check --workspace` + targeted smoke verifying `action_id="../../../system/shutdown"` is rejected before HTTP dispatch and upgrade staging creates an owner-only random dir.

- [x] **V3-W1A.2 `[Impl]` Mesh Mutual Auth, Supabase Private Broadcast & SecretStore Hardening**
  - Files: `crates/liand/src/{mesh,cloud,secrets}.rs`, `supabase/migrations/20261214000001_private_broadcast_rls.sql`, `scripts/assemble-release.mjs`, `.github/workflows/release.yml`
  - Mesh: require server Ed25519 signature over client nonce during `/v1/peer/ws` handshake, authenticate remote action frames with session HMAC/MAC + monotonic sequence, and enforce peer `node_id` ownership isolation on task upserts/removals.
  - Cloud: join Supabase Broadcast with `private: true` + add Realtime authorization RLS migration; require HTTPS for non-loopback Supabase URLs; deduplicate Broadcast + Queue action execution via shared `action_id`; enforce task owner check on Broadcast removal.
  - Secrets & Release: implement real Windows DPAPI (`CryptProtectData`) persistence in `secrets.rs`, never delete legacy secret if new write fails, and fail release assembly when signing config is partial/mismatched.
  - Check: `cargo check --workspace` + `node --check scripts/assemble-release.mjs`.

### Wave 1B: Long-Run Endurance, OTLP Replay & Battle-Tested Collectors
- [x] **V3-W1B.1 `[Impl]` Bounded CLI/OTLP/Guardrails & Collector Lifecycle Fixes**
  - Files: `crates/liand/src/collectors/{mod,cli,claude_code,codex,orca,sysinfo_col}.rs`, `crates/liand/src/{otlp,guardrails}.rs`
  - `cli.rs`: bound poll stdout/stderr (256 KiB) and stream line reads (64 KiB); transition stream tasks out of `Running` on EOF/exit.
  - `claude_code.rs`: preserve existing `payload.pid` / `procStart` across hook upserts and check `(pid, procStart)` liveness so abruptly killed hooked sessions do not stick `Running` for 4h.
  - `codex.rs`: age stale hook statuses; widen `session_meta` peek to 64 KiB.
  - `orca.rs`: run session aging even when DB/WAL mtime is unchanged and reconcile/remove deleted rows.
  - `sysinfo_col.rs` / `mod.rs`: seed an initial sysinfo sample and periodic low-frequency summary even without `WsTier::Detail` subscribers.
  - `otlp.rs`: expand replay dedup cache to 4,096 entries (fixing 129-item batch retry double-charging) and map OTel GenAI v0.1.0 inference input/output/cache-write metric names alongside legacy names.
  - `guardrails.rs`: never overwrite an existing unresolved permission/user decision; bound interned tool names.
  - Check: `cargo check --workspace` + targeted unit/smoke check on OTLP 129-item retry idempotency and CLI stream EOF transition.

- [x] **V3-W1B.2 `[Impl]` Real Day-1 Adapters for OpenCode, Gemini CLI, Cursor & Aider**
  - Files: `crates/liand/src/collectors/{passive,opencode,gemini,cursor,aider}.rs`
  - `opencode.rs`: read-only SQLite discovery for `~/.local/share/opencode/opencode.db` (fallback to legacy JSON dirs).
  - `gemini.rs`: scan non-`$set` JSONL records so `sessionId` and latest message summary survive trailing `{$set:{lastUpdated}}` lines.
  - `cursor.rs`: order SQLite sessions by activity timestamp and extract bounded previews from >128 KiB blobs instead of dropping them.
  - `aider.rs`: discover repo-local `.aider.chat.history.md` from active git roots / watched workspaces alongside `~/.aider`.
  - Check: `cargo check --workspace`; run `liand` locally and verify `~/.local/share/opencode/opencode.db` sessions are discovered cleanly.

### Wave 1C: API Auth, State Retention, Spaces/Decision Truth & Cross-Surface UI
- [x] **V3-W1C.1 `[Impl]` Local Web Bootstrap Auth, WS/Retention Bounds, Decision Truth & Real Spaces**
  - Files: `crates/liand/src/{api,state,db,context,spaces}.rs`, `crates/lian-cli/src/ui.rs`, `spaces/*/space.toml`
  - `api.rs` + `ui.rs`: stop minting Local Web auth cookie on bare `GET /` from `Host` header alone; require one-time bootstrap token (`lian ui --web` passes `?bootstrap=<token>`, consumed via `POST /api/bootstrap` or one-time query exchange) and enforce Host + Origin checks on Cookie-authenticated `/v1/ws`; cap WS message size to 1 MiB, connection count, and write timeout; add authenticated `GET /v1/artifacts/file` for Local Web image/file previews and unify `artifact.uri` resolution.
  - Decision truth (`api.rs`): resolving with `option_id == "focus"` focuses the terminal and records `focused_at` WITHOUT clearing `task.decision` or flipping `WaitingInput` → `Running`.
  - Retention (`state.rs`, `db.rs`): bound retained completed tasks, artifacts per task, and capsules; filter stale rows before eager startup load; cascade-clean auxiliary maps in `remove_task`.
  - Handoff (`context.rs`): write unique per-handoff files (no shared `.lian-handoff.md` clobber) and report honest launch command/output/exit status.
  - Spaces (`spaces.rs`, `spaces/`): run extractors only for active/enabled Spaces, require real evidence (URI/diff/check) instead of manufacturing blank inferred artifacts, refresh inferred summaries, implement `${space.repo_path}` variable interpolation, and replace 250 ms idle polling with event-driven watch.
  - Check: `cargo check --workspace`; `curl -i http://127.0.0.1:<port>/` no longer sets `Set-Cookie` without a bootstrap token; `focus` preserves `WaitingInput` + `decision`.

- [x] **V3-W1C.2 `[Impl]` Cross-Surface UX Truth, Syntax Diff/Markdown Previews & 3-Stage Onboarding**
  - Files: `app/src/store/daemon.ts`, `app/src/widgets/{ArtifactCard,CompareBar,DecisionCard,HandoffMenu}.tsx`, `app/src/windows/{Dashboard,FloatingHud,MobileCompanion,OnboardingWizard,TerminalDashboard}.tsx`, `app/locales/{en,zh-CN}.json`
  - Separate "Jump to terminal" (keeps blocker visible), "Dismiss alert", and real Resolve across Desktop, HUD, TUI, and Mobile.
  - Add unified danger-confirmation guard on `FloatingHud`; subscribe `MobileCompanion` to remote-action feedback toasts; surface Handoff packet path, command, and output/exit status in `HandoffMenu` and `TerminalDashboard`.
  - Upgrade `ArtifactCard` with colored unified diff rendering (`+`/`-`/`@@`), clean Markdown preview formatting, authenticated Local Web `/v1/artifacts/file` image URLs, and `{taskId, artifactId}` preservation in `CompareBar` / `Dashboard` / `MobileCompanion`.
  - Upgrade `OnboardingWizard` to show **Configured → Receiving Events → First Proof Received** plus a safe one-click sample trigger.
  - Check: `cd app && nsh check && nsh build && nsh test`.

- [x] **V3-W1C.3 `[Review]` Release-Archive Smoke & Security Re-Verification**
  - Keep release metadata at **0.1.1** as requested on 2026-12-14; verify current-source combined archives contain `desktop/`, `tui/`, `web/`, `plugins/`, and `spaces/`, and re-run `scripts/bench.sh` + security smoke checks. No version bump, tag, or publication is part of this review.
  - 2026-12-14 HTTP-client follow-up (Linux x86_64, dirty `main`): retained hyper/rustls and added env proxies, bounded CONNECT, cross-origin credential stripping, and body-replay protection. Workspace all-target checks, 59 tests, release build, and three real-daemon proxy smoke cases pass; `liand` is 6,128,104 B (5.844 MiB), with 163,352 B below the 6 MiB limit.
  - Current-source **0.1.1** Desktop/TUI/Web packages and combined/headless archives are verified, including checksums, complete asset copies, and exact release-binary identity. Rust workspace checks and **59 tests**, NSH check/build and **19 tests**, seven real-daemon security smoke groups, and the unmodified 60-second benchmark (**9/9 gates**, RSS 9,096 KiB, zero idle DB/WAL changes and WS messages) pass. The actual combined archive runs native Desktop without `nsh` on PATH and TUI PTY interaction/clean exit at 80×24 and 120×36.
  - `scripts/release-smoke.mjs` now gates checksum, safe extraction, layout, architecture, metadata, Local Web bootstrap, and host-matched runtime; missing Spaces, metadata mismatch, traversal/escaping links, and bad checksums are rejected. CI/release workflows use actual archives, with Python 3.13, workspace checks/tests, and Linux release benchmark; script syntax, modified shell blocks, and both workflow YAML files validate.
  - Local acceptance evidence and reproducible command: [`benchmarks.md`](benchmarks.md), W1C.3 follow-up (2026-12-14). Windows GNU `lian-core --all-targets` check passes, but full Windows native runtime and remote CI were not executed locally; foreign architectures are explicitly inventory-only. NSH used its full-featured prebuilt Linux runner after self-build failed, and the packaged app passed real launch. An earlier idle-WS fluctuation remains unconfirmed, not claimed fixed. No version bump, tag, commit, or publication.

---

## Wave 2 (`v0.1.1`): 2027 Protocol & Workflow Bets
- [ ] **V3-W2.1 `[Lead + Impl]` Compaction-Churn & Tool-Catalog-Bloat Guardrails + User-Authorized Stop**
- [ ] **V3-W2.2 `[Lead + Impl]` Claude Code `PermissionRequest` Bidirectional Approval & Capability-Gated ACP Adapter**
- [ ] **V3-W2.3 `[Lead + Impl]` Transcript-Grounded Context Handoff & Shareable Redacted Proof/Handoff Receipt (`lian receipt`)**
- [ ] **V3-W2.4 `[Impl]` Windows Foreground Transfer, WSL2 ↔ Windows Terminal, GNOME/KDE Wayland & macOS Per-Tab Focus**

- **2026-12-14 integration evidence — Wave 2 remains open:** current-source Rust all-target checks, **73 tests**, release build, independent final review (zero open findings), NSH check/build and **19 tests**, real IPv4/IPv6 approval/ACP/progress/stop smoke, IPv4 Receipt, packaged TUI, and native light/dark Receipt interaction pass. Source-time progress/replay and no-Detail sysinfo idle updates are repaired; details and limits: [`benchmarks.md`](benchmarks.md), Wave 2 follow-up.
  - Unmodified 60-second benchmark: **9/9 script gates**, `liand` **6,286,600 B**, `lian` **3,628,976 B**, RSS **9,296 KiB**, zero DB/WAL metadata changes and WS application messages. No new Cargo crates; metadata stays **0.1.1 / build 2**.
  - Raw IPC is **0.042 ms median**; full CLI spawn + IPC is **0.57 ms median**. The latter passes the script's `<5 ms` gate, not a strict `<0.5 ms` complete-invocation reading of the Wave 2 contract. No thresholds were changed, and no Wave 2 checkbox is marked complete.
  - At this 2026-12-14 checkpoint, Linux X11 Deep Focus was exercised, but Windows/WSL2, GNOME/KDE Wayland, and macOS native focus remain unverified. Shared-core Windows/macOS checks are not full native acceptance; Windows GNU workspace checking lacks its C compiler. Native clipboard delivery, motion/reduced-motion, and desktop-portal shortcuts had not been verified, and Wave 2 archives had not been rebuilt. No project commit, tag, publication, or external CI run.

- **2026-12-15 local-only acceptance — Wave 2 remains open:** no production source change; ordinary pre-Tokio no-wait Hook, Cargo dependency set, accepted Rust binary identities, and **0.1.1 / build 2** metadata are unchanged. Evidence and explicit limits: [`benchmarks.md`](benchmarks.md), local-only follow-up.
  - Fresh Linux Desktop/TUI/Web packages and combined/headless archives built under `dist/wave2-local-20261215/`; independent checksums, safe inventories, metadata/resources, three plugin files (two manifests and one RPC helper)/eight Spaces, and exact archived Rust binary identity pass. NSH automatically added its missing `linux-linker`; this was not an entirely installation-free/cached-only packaging run. No additional system/toolchain installation was performed.
  - Actual combined archive runtime/security and 16-color TUI interaction at **80×24 / 120×36** pass, including clean exit/terminal restoration. Actual headless archive passes isolated direct-daemon/archived-CLI version, emit/status, doctor, HTTP 401, and no-Web-bundle checks; owned processes/state cleaned up.
  - Fresh native light/dark Receipt interaction and **811-byte X11 clipboard readback** pass: same-capsule reconstructed PR Receipt matches except generated footer export timestamp, synthetic credential absent, two redactions. UI feedback correctly remains `requested`. Light Menu/toast entrance filmstrips were inspected; full motion/finishing checklist, native reduced-motion, and automatic trigger-focus restoration are not accepted.
  - One isolated startup/IPC diagnostic: raw UDS **0.064 ms median**, complete CLI **0.626 ms median**. Proxy controls are not an additive decomposition; at this pre-amendment checkpoint, the strict full-invocation **`<0.5 ms`** contract was unmet. Ordinary Hook path and benchmark thresholds were not changed.
  - Final quiet **unmodified 60-second benchmark passes 9/9**: raw IPC **0.076 ms median / 0.112 ms p95**, complete CLI **0.66 ms median / 1.01 ms p95**, RSS **9,716 KiB (9.49 MiB)**, zero DB/WAL metadata changes and WS application messages. Values are from this single pre-amendment run; they did not meet the former strict full-CLI `<0.5 ms` requirement. The subsequent user-approved amendment is recorded below.
  - Fresh headed Chromium Web interaction passes: live task/artifact without reload, Delivered/Inspector/Handoff/Receipt, exact request/transcript goal, and observed `Copied redacted receipt (0 redactions)` feedback. **Web-only Menu reduced-motion** passes the captured entrance comparison; browser clipboard readback, Web toast reduced-motion, and native Desktop reduced-motion are not established. Local screenshots, runtime proof and exact final benchmark output are preserved beside the archives under `evidence/`.
  - **Unverified (未验证), skipped locally:** Windows/WSL2, GNOME/KDE Wayland, macOS native focus, native reduced-motion, automatic Menu trigger-focus restoration, real screen-reader acceptance, and desktop-portal global shortcuts. At this pre-amendment checkpoint, no global desktop preference changes, project commit, Git tag, signing, publication, updater-manifest generation, or external CI run. No Wave 2 checkbox is marked complete.

- **2026-12-15 user-approved latency amendment:** full ordinary CLI warm-invocation median is now **`<0.7 ms`**; raw UDS IPC remains **`<0.5 ms`**, measured separately. `scripts/bench.sh` enforces the new full-CLI limit in both Hyperfine/Python branches instead of its former `<5 ms` gate; no ordinary Hook implementation change or other gate relaxation.
  - One updated **60-second benchmark passes 9/9**: full CLI **0.46 ms median / 0.55 ms p95**, raw UDS **0.043 ms median / 0.056 ms p95**, RSS **9,772 KiB (9.54 MiB)**, zero DB/WAL metadata changes and WS application messages. These are one run's values, not combined with older runs or claimed as a code optimization.
  - Fresh `cargo check --workspace --all-targets`, benchmark syntax and patch-hygiene checks pass. Earlier 73 Rust / 19 app tests remain prior executions. Cargo dependency set, accepted Rust release identities and **0.1.1 / build 2** remain unchanged.
  - Small original text/JSON evidence is retained in [`verification/wave2-linux-20261215/`](verification/wave2-linux-20261215/README.md); generated `/dist/` archives/media remain local and ignored. The latency condition is satisfied locally, but previously unverified native-platform/UI items remain open. The user authorized a local source commit, not push/tag/signing/publication/external CI. No Wave 2 checkbox is marked complete.

- **2026-12-22 user-approved latency amendment:** full ordinary CLI warm-invocation median gate relaxed from **`<0.7 ms`** to **`<0.80 ms`** after the hosted Release runner measured **0.73 ms median / 0.76 ms p95**; raw UDS IPC remains **`<0.5 ms`**, measured separately. `scripts/bench.sh` enforces the unrounded `<0.8` full-CLI predicate and displays `< 0.80 ms`; sample count, warmups, settle/idle windows and all other gates are unchanged. Dated benchmark records above retain their original thresholds.
  - A subsequent hosted Release run measured **0.87 ms median / 0.90 ms p95** on the same Rust binary, so the user relaxed the target again to **`<1.00 ms`** later on 2026-12-22; `scripts/bench.sh` now compares against `1.0` and displays `< 1.00 ms` with all other gates unchanged.

---

## Wave 3 (`v0.1.1`): 10K-Star Distribution & Launch Flywheel
- [x] **`[Lead]` Local Readiness & File-Level Handoff Draft**
  - Prepared on **2026-12-15 after source commit `4ecbfae`**: [`v3-wave3-prep.md`](v3-wave3-prep.md) records existing capability, proposed contracts, exact target files, minimal real-binary acceptance and external blockers. This completes preparation only, not contract approval, implementation or release acceptance.
  - Full ordinary CLI `<0.7 ms` / raw UDS `<0.5 ms` gates pass locally; version remains **0.1.1 / build 2**. Carry forward native-platform/full-UI acceptance debt and microkernel budgets. No public-channel availability or partner results are claimed.
  - No global installation, remote CI, tag/push, signing, publishing, upload or outreach is authorized by this draft.

- [x] **V3-W3.0 `[Lead]` Contract Reconciliation & Approval**
  - **2026-12-15:** froze [`v3-wave3-spec.md`](v3-wave3-spec.md) against source baseline `6d7fe92`; reconciled optional-signing drift with the implemented pinned daemon verifier, keeping initial installer checksums and native NSH signing separate.
  - Locked bounded per-installation ownership, synchronous zero-write uninstall preview, explicit removal confirmation, exact config/Hook rollback, manager deferral and preserved user data. Installer registration stays local/secret-free; no new daemon RPC/SQLite schema or background ownership polling.
  - Claude Code **2.1.288** / OpenCode **1.19.5** use actual vendor/pinned-host contracts. Native permissions remain direct-setup-only; `--plugin-hooks` is an explicit ownership handoff, not assumed host deduplication. Implementation/runtime gates remain below; W3.3 is excluded from this execution.

- [ ] **V3-W3.1 `[Impl]` Published Package Managers (Homebrew Tap, Scoop Bucket, Winget PR, `cargo-binstall`, AUR) + Persistent PATH + `lian uninstall`**
  - [x] **W3.1A — Linux reversible-lifecycle component:** `scripts/install.{sh,ps1}`, `crates/lian-cli/src/{main,service,upgrade}.rs`, new `uninstall.rs`, and `docs/agent-install.md`. Implement approved ownership receipts, idempotent persistent PATH/real Desktop launchers, zero-write uninstall preview, retained user data, exact owned Hook rollback and manager ownership.
  - [x] **W3.1B — Linux offline-distribution component:** extract package renderer into `scripts/assemble-release.mjs`; update `.github/workflows/{release,ci}.yml`, manager templates and crate publication metadata; validate package-share plugin/eight-Space discovery from arbitrary CWD via `crates/liand/src/{plugins,spaces}.rs` and CLI service propagation. Keep combined/headless/native feeds distinct and preserve Nix's source route.
  - Check: private local-archive install → repeat install → fresh-shell PATH → uninstall dry-run/removal with user data/unrelated hooks/second copy retained; real hash-to-manifest rendering and arbitrary-CWD runtime. No real-profile/service changes. Windows lifecycle, registry/channel publication and full release-matrix verification remain separate unverified gates.

- [ ] **V3-W3.2 `[Lead + Impl]` Native Scenario Screenshot READMEs & Claude Code / OpenCode Embedded Plugins**
  - [x] **W3.2A — Linux thin-adapter component; native host loading unverified:** verify supported host versions/schemas, then add proposed `tooling/lian-inbox/` and `tooling/opencode-lian/` using existing CLI/Hook/MCP/Receipt. Preserve direct no-wait Hooks, bounded permission fallback, custom data-dir, deduplication and exact configuration ownership; no model API or automatic daemon download/upload.
  - [x] **W3.2B — Local scenario screenshots in both READMEs:** **2026-12-17 user clarification** replaces the video-first deliverable with actual UI screenshots; the **complete interaction-chain demo belongs to the later video implementation**. Eight reviewed native PNGs show Waiting decision, Delivered Artifact, Inspector and no-launch LCP result in Light/Dark, embedded directly in `README{,.zh-CN}.md` with explicit synthetic-input labels, opaque sandbox alias/path masks and [source/byte/hash manifest](media/wave3/manifest.json). Existing native capture evidence is reused; no new screenshot driver or Golden run is required. Failed source runs remain failed; this does not certify full finishing/platform/release acceptance.
  - Check: image pixels/captions, legibility/privacy/appearance, source hashes/dimensions and README references. Existing private-daemon adapter smoke and actual supported-host load/unload remain separate. No new image-driver, full interaction run, 20s/60fps or hosting gate applies to current screenshot delivery.
  - **Deferred extension — complete interaction demo + video:** implement and verify Waiting → Jump (blocker preserved) → Artifact → grounded Handoff/redacted Receipt as a video slice. Before separately authorized recording, fix/join continuous privacy monitoring and preserve finite poll provenance and strict ownership/admission/time bounds; then inspect real Light/Dark motion/frames/redaction, duration and encoded fps. Existing experimental scripts/failed movies are not accepted video evidence; no recording/upload/hosting authorization is implied.

- [ ] **V3-W3.3 `[Lead]` Design-Partner Round (20 Multi-Agent Devs) → Show HN / X / Reddit / V2EX / B站 Flagship Launch Waves**
  - Prepare consent, platform sampling, first Event+Proof activation, Day-7 denominator/window/meaningful-use definitions, optional reviewed redacted feedback, channel owners/permissions and rollback. For a denominator of 20, **>40% means at least 9 retained participants**, not 8; these are targets, not results.
  - Do not add default analytics or contact/recruit/post/upload during preparation. User-authorized channel distribution and real install/native acceptance precede the actual partner round and public launch.

**Current local slice — Linux components, prior unrecorded Golden, Escape/core-focus checks and README scenario images passed locally; latest combined driver/full finishing remain unaccepted; complete demo/video deferred:**

- **W3.0 frozen; W3.1A passed6/6 lifecycle groups and4/4 upgrade paths**, including prior pair/receipt/recovery-daemon restoration and captured graceful cleanup. Earlier failures remain preserved. Explicit private Bash startup passed; DEFAULT login startup, Windows lifecycle and signed releases remain unverified. See [build/lifecycle](verification/wave3-linux-20261215/current-build.json).
- **W3.1B passed5/5 current-binary Linux groups once**: combined/headless **60,803,608B /4,747,208B**, actual hash-to-manifest rendering and four real share/adjacent/env/user discovery cases. Historical Desktop/TUI/Web7/4/128 file bytes match, not a new UI build/launch; offline source inventories include both new build scripts. See [distribution](verification/wave3-linux-20261215/distribution-current.json).
- **W3.2A's full Linux fixture passed once, exit0**, including marker/ownership, actual Claude Code strict validation, Receipt/MCP/pending/burst/deadline/disposal, direct-mode return and offline fallback. Captured cleanup passed37 entries/unknown0/unreaped0; report/scope, nine current sources and both binaries were verified. The seven-existing-caller correction preserves original assertions, and its EPIPE acceptance branch was not exercised in this successful run (count0). Native Claude Code/OpenCode host load/unload remains unverified. See [plugin](verification/wave3-linux-20261215/plugin-current.json).
- **2026-12-15 native media archive — W3.2B's original eight attempts failed without media and remain closed.** Within that archive, no appearance-selected checkpoint, Dark or Golden flow passed. The last unchanged5000ms readiness deadline failed with “Expected owned native label is unavailable”, startup pending6 and aggregate pending-search16. Causal `command_failure` was absent/null; no particular label/window/PID/mapping/platform cause is established. Guarded cleanup237/original-FD private empty-root audit passed; individual unpersisted process counters remain null. All31 native records and source-specific earlier failures remain in [media](verification/wave3-linux-20261215/media-current.json). Original15s/3s/5000ms deadlines and positive UI/PID/ROI/privacy/process/FD guards remain. The separately authorized unrecorded follow-up below does not restart that movie iteration or backfill its missing evidence.
- **2026-12-16 unrecorded Golden component passed once in a single Light → Dark `both` invocation, exit0:** both themes completed14/14 `nsh.activate` actions, real owned-terminal XTEST acknowledgement, Artifact, grounded no-launch Handoff, and native Receipt readback (1182/1181B,3 redactions each). Both fixtures stopped and retained empty original roots. The earlier combined Dark visible-search failure was not reproduced; its specific cause remains unknown and its failed record unchanged. See [native follow-up](verification/wave3-linux-20261216/README.md) and [finite identities/results](verification/wave3-linux-20261216/native-interaction-current.json).
- **Earlier targeted finishing failed, with records preserved:** first finishing refused Light Close panel / Dark Inspect reopening with `incomplete-scope,matches150`; no keys were sent. The cache-refresh comparison failed and was reverted; its Light LCP Escape2→0 and earlier41-PNG/six-root/24-PID audit remain historical, not rewritten by the repair.
- **Current-source Escape and core keyboard focus repair passed locally in both themes:** an unfixed source-mapped build reproduced result Escape2→0; a mounted result-owned binding repaired it to2→1, followed by panel1→0. A native trigger ref restores focus after result dismissal. Current bundle `76a2fa…` passed all seven core Tab/Return/Escape restoration/reopening checks in Light and Dark, without driver refocus or semantic activation substitution. The latest combined call nevertheless exited1 on a latched 700ms privacy-timer `verify-scene`/xdotool visible-search failure; the separately saved synchronous final Dark scene passed. Neither complete Golden nor full finishing is accepted for that call. Earlier focus failures and the overlong fixture's captured-terminal exit remain failed.
- **Bounded inventory handling is verified, not unknown-scope admission:** finite query/cause diagnostics recognize only missing proxies/state or installed `GLib.Error`/`atspi_error` code1; unknown exceptions, PID/bounds/modal ambiguity still refuse. Native role-query readiness recovered3/2 times in Light/Dark; pre-dispatch deadline/refusal smoke passes, with one DoAction outside retries and no deadline extension. Seven repair calls/eleven fixtures were audited:112 native PNGs, eleven retained empty roots,44 captured-PID and seven driver-PID absences; frozen binaries/UI,31 historical native records and six benchmark artifacts match. Receipt perceptibility above Inspector, Toast Dismiss, full motion/finishing and other platforms remain unverified. No SDK update, recording, publication or new commit.
- **2026-12-17 read-only scene/search isolation passed once, not a Golden rerun:** one new startup-theme-unmodified fixture exited0 in6.108s with7 scene checks,4 timer calls,8 finite sidecars and11 search queries, no UI input/clipboard/screenshots. Timer/final overlap was observed without rejection; app/terminal visible/all counts were1/2. The historical Dark synchronous final scene passed; its failed exit1 came from a previously/in-flight latched700ms privacy-timer error, whose instantaneous cause is unestablished. A separate three-schedule protocol confirms the normal driver's late-guard completion race; it is not fixed and was not the recorded Dark false-pass schedule. One empty original root,4 captured-PID/one driver-PID absences, prior7 repair records, historical UI parents and6 benchmark artifacts were read-only verified. No production driver/app edit, extra Golden run or recording. See [isolated evidence](verification/wave3-linux-20261217/README.md).
- **2026-12-17 README scenario-image material passed:** Waiting, Delivered Artifact, Inspector and prepared no-launch LCP result are embedded directly in both READMEs, with theme-aware Light/Dark variants. Eight native PNGs total744,554B; actual pixels, privacy, explicit alias/path masks, original/output hashes and1012×711 dimensions were reviewed. Individual image acceptance does not reclassify the source run's failed exit1. No new full-chain/image driver is kept or run; the extra prototype was withdrawn while preserving earlier repairs. The **complete interaction-chain demo is deferred to the video implementation**, not a screenshot gate. See [images and source notes](media/wave3/README.md).
- **Final quiet current-binary60s benchmark passed9/9, exit0**, after all eight native attempts stopped: full CLI **0.63ms median /0.86ms p95**, raw UDS **0.050ms median /0.087ms p95**, RSS **9,356KiB (9.14MiB)**, zero DB/WAL metadata changes and WS application messages. Source/binary hashes, guarded cleanup and independent read-only original-root audit passed. The [final scope/output](verification/wave3-linux-20261215/benchmark-final.json) is separate from the [first quiet window](verification/wave3-linux-20261215/benchmark-current.json) after attempts1–4 (0.61/0.066ms,9,348KiB); neither record is overwritten, merged or claimed as timing optimization. Unrounded median gates remain full CLI<0.7ms/raw UDS<0.5ms; DB/WAL proxy, WS startup/control exclusions and daemon-only RSS limits apply.
- The frozen normal release measures **lian3,634,888B /liand6,045,360B**, with both strict size gates and64 recorded source hashes verified. Final native-Linux `cargo check --workspace --all-targets --locked --offline` passed without warnings after native closure; it did not execute a new test suite. GNU relocation packing preserves PIE/BIND_NOW/RELRO/unwind and the profile while explicitly requiring **glibc2.36+**; older-GNU source opt-out has no size promise. `Cargo.lock` and the64 recorded Rust/lifecycle inputs remain unchanged; the later app repair has separate current source maps and runtime pins. See [footprint history](verification/wave3-linux-20261215/footprint-checkpoints.json) and the [local record](verification/wave3-linux-20261215/README.md).

Current README scenario images are accepted locally; **complete interaction demo/video is deferred**, not a current screenshot-delivery gate. Full finishing/reduced-motion/accessibility, unavailable native platforms, DEFAULT login startup, native hosts/managers, signing/publication, remote CI and external hosting remain unverified or failed where noted; historical failed movies stay failed. Historical Wave2 data does not certify new source. Publication/W3.2 parents stay unchecked because their separate readiness gates remain. The earlier user-authorized local source commit on 2026-12-16 is separate from these follow-ups; this work created no new commit, push/tag, full-chain run, recording, signing/publication/upload or real-profile/service/global-setting changes. **W3.3 remains excluded.**

