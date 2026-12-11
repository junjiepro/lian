# Lian (涟) — Agile Milestone & Task Breakdown

> Workflow:
> - **`[Lead]`** = `claude code + gemini-4-neno-cc-format` (Architecture, UI Design, NSH Design System, Review)
> - **`[Impl]`** = `claude code + gpt-6.1-sol` (Implementation, Runnable Delivery)
>
> Rule: **Runnable-first, high-performance-first, NO over-testing.** Every task defines a minimal runnable check.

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

- [ ] **M6.4 `[Lead + Impl]` Unified / Cooperating Updater (Future, not implemented)**
  - A combined-only distribution requires coordinated component updates/restarts and migration for native-only installations. Keep native-only assets and NSH `latest.json` until this exists; redirecting the current native updater to combined archives breaks its format/restart flow.
  - Future acceptance: upgrade both existing combined and native-only installations, reopen the intended copy, and verify daemon/UI versions before retiring native assets.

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
