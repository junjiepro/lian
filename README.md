# Lian 涟

Local-first, high-performance, plugin-driven **Task & Agent Status Hub** built with **Rust** (`liand` + `lian` CLI) and **Native Shell (`nsh.dev`)** (Desktop Tray / Floating HUD / Standalone Dashboard / TUI / Web / Mobile).

## What Works Today (M0 + M1 + M2 + M3 + M4)

- **Zero-login, background-running Rust daemon (`liand`)**: SQLite WAL state + low-overhead HTTP & WebSocket API (`127.0.0.1:47291`) + persistent Ed25519 node identity.
- **Built-in Collectors**:
  - **Orca (`orca.dev`)**: Passive read-only adapter against `~/.orca/agent-session-domain.db` (WAL mtime-gated, zero idle queries) with **automatic parent-child deduplication** linking Claude Code / Codex sessions spawned by Orca.
  - **Claude Code**: Real-time hook ingestion (`lian hook claude-code`) + passive `~/.claude/sessions/*.json` & PID liveness detection.
  - **Codex**: `notify` hook ingestion (`lian hook codex`) + passive `$CODEX_HOME/sessions/` JSONL watcher.
  - **Generic CLI & System**: Built-in cross-platform `sysinfo` (`CPU / RAM / Load / Top processes`), `docker info --format '{{json .}}'`, and live CLI source addition (`lian source add`).
- **L1 & L2 Plugin System + Interactive Actions + MCP Server (M2)**:
  - **L1 Declarative Plugins**: TOML manifests (`plugins/*.toml` or `~/.lian/plugins/*.toml`) managed via `lian plugin list/install/enable/disable/remove` and GUI drawer.
  - **L2 External stdio JSON-RPC 2.0 Plugins**: Crash-isolated subprocess host (`kind = "stdio_rpc"`) supporting `lian.init`, `lian.refresh`, `lian.action` → `task.upsert` / `task.remove` (see `plugins/demo-rpc.toml` + `plugins/demo-rpc.mjs`).
  - **Interactive Actions & Notifications**: `focus`, `rerun`, `mute`, `dismiss`, and custom `plugin_rpc` actions (`lian action <task> <action>` + UI buttons), plus non-blocking OS desktop notifications when tasks enter `WaitingInput` (30s cooldown, muteable, `LIAN_NO_NOTIFY=1` opt-out).
  - **MCP Server**: `lian mcp` exposes `lian_list_tasks`, `lian_waiting_tasks`, `lian_emit_task`, `lian_list_nodes`, and `lian_invoke_action` over stdio JSON-RPC 2.0.
- **Multi-Machine Direct Mesh — No Login Required (M3)**:
  - **Ed25519 Peer Authentication**: Challenge-response handshake on `/v1/peer/ws` with pinned public keys and one-time pairing codes (`lian node pair-info`).
  - **Transports & Discovery**: Direct LAN/Tailscale WebSocket, managed `ssh -N -L` tunnels (`--ssh-target user@host`), and optional LAN UDP discovery (port `47292`).
  - **Cross-Node Boards, Remote Board Viewer & Permission Guardrails**: Filter tasks across nodes (`@hostname` badges), inspect remote boards (`lian node boards <node>`), forward actions across nodes, and enforce live `read | action | admin` permission tiers (`lian node set-perm <node_id> read`).
- **Multi-Surface UI (`app/` via Native Shell)**:
  - **System Tray + Quick Popup** (`Tray.set` + `popup` window)
  - **Lightweight Floating HUD** (`panel` + `level="floating"` + `activate={false}`, toggleable via `Ctrl+Alt+L`) — sits beside Orca & terminals without stealing focus
  - **Standalone Multi-Board Dashboard** (with Inspector, Sources & Plugins drawer, Nodes & Mesh drawer, and optional Supabase Cloud drawer)
  - **TUI, Mandatory-Login Web & Mobile (iOS / Android Companion)** targets from the same TSX codebase
- **Supabase Cloud Sync, Mandatory-Login Web & Mobile Companion (M4)**:
  - **Two-Tier Sync**: Postgres Control Plane with strict per-user RLS (`supabase/migrations/20261209000001_lian_cloud_schema.sql` for `lian_nodes`, `lian_boards`, `lian_task_snapshots`, `lian_action_requests`, `lian_push_devices`) + ephemeral Supabase Realtime Broadcast (`realtime:lian:user:<uid>`) for live status transitions, two-way board updates, and remote action relay. `TaskItem.raw` is excluded from cloud sync by default.
  - **Bring-Your-Own Supabase Project**: Configure via `--supabase-url` / `LIAN_SUPABASE_URL` + `--anon-key` / `LIAN_SUPABASE_ANON_KEY` (or Desktop **Cloud** drawer / Web login screen).
  - **Mandatory-Login Web App (`nsh package --target web`)**: Enforces Supabase Auth login (`CloudAuthScreen`) before showing synced nodes, cross-node boards, and remote actions.
  - **iOS / Android Companion (`MobileCompanion`)**: Safe-area touch-first layout with native `TabBar`, Android `BackHandler`, `Haptics`, device registration in `lian_push_devices`, app badge count sync, and `WaitingInput` alerts.
- **Agent-Ready CLI (`lian`)**: `status [--json] [--waiting] [--node ...]`, `watch --ndjson`, `emit`, `action`, `plugin`, `node`, `cloud`, `mcp`, `hook`, `setup`, `board`, `source`.

---

## Quick Start (Windows & Linux)

### 1. Build & Start the Background Daemon
```bash
cargo build --workspace
./target/debug/lian daemon start
./target/debug/lian daemon status
```

### 2. Inspect Live Status via CLI (Humans & AI Agents)
```bash
./target/debug/lian status
./target/debug/lian status --waiting
./target/debug/lian status --json
./target/debug/lian watch --ndjson
```

### 3. Enable Real-Time Claude Code / Codex Hooks (Optional)
```bash
./target/debug/lian setup claude-code --dry-run   # preview first
./target/debug/lian setup claude-code             # install hooks
./target/debug/lian setup codex                   # install Codex notify hook
```

### 4. Plugins (L1 & L2), Actions & MCP Server
```bash
# Manage L1 TOML & L2 stdio JSON-RPC plugins
./target/debug/lian plugin list
./target/debug/lian plugin enable plugin.demo-rpc
./target/debug/lian action plugin:demo-rpc ping

# Or add any ad-hoc CLI source
./target/debug/lian source add --id uname --name "Kernel" -- uname -sr

# Run as a stdio MCP server (for Claude Code / Codex / Orca)
./target/debug/lian mcp
```

### 5. Multi-Machine Ed25519 Mesh (LAN / Tailscale / SSH Tunnel)
```bash
# On remote machine B (expose on LAN/Tailscale or tunnel over SSH):
LIAN_HOST=0.0.0.0 ./target/debug/liand
./target/debug/lian node pair-info

# On machine A (Direct LAN/Tailscale):
./target/debug/lian node add --name gpu-box --address http://<host>:47291 --pair-code <code> --pubkey <pubkey>

# Or via managed SSH tunnel (keeps remote liand on 127.0.0.1):
./target/debug/lian node add --name gpu-box --ssh-target user@gpu-box --pair-code <code>

# Inspect remote nodes, tasks, remote boards & live permission tiers:
./target/debug/lian node list
./target/debug/lian status --node gpu-box
./target/debug/lian node boards gpu-box
./target/debug/lian node set-perm <peer_node_id> read   # downgrade to read-only immediately
```

### 6. Supabase Cloud Sync (M4 — Optional on Desktop, Mandatory on Web & Mobile)

1. **Apply the RLS schema migration** once on your Supabase project (via Supabase Dashboard SQL Editor or CLI):
```bash
# Option A: Supabase CLI
supabase link --project-ref <your-project-ref>
supabase db push

# Option B: Paste `supabase/migrations/20261209000001_lian_cloud_schema.sql` into the Supabase SQL Editor
```
2. **Connect any local `liand` daemon** (CLI or Desktop **Cloud** drawer):
```bash
export LIAN_SUPABASE_URL="https://<your-project-ref>.supabase.co"
export LIAN_SUPABASE_ANON_KEY="<your-publishable-or-anon-key>"
./target/debug/lian cloud signup --email you@example.com --password '<password>'
# or sign in on additional machines:
./target/debug/lian cloud login --email you@example.com --password '<password>'
./target/debug/lian cloud status
./target/debug/lian cloud sync
```

### 7. Launch the UI (Desktop / TUI / Web / iOS / Android)
Install Native Shell (`https://nsh.dev/docs/installation`):
- **Linux**: `curl -fsSL https://nsh.dev/install.sh | sh`
  - Debian/Ubuntu runtime libs for native desktop host: `sudo apt-get install libwebkitgtk-6.0-4 libgtk-4-1`
- **Windows (PowerShell)**: `irm https://nsh.dev/install.ps1 | iex`

Then run or package any target:
```bash
cd app
nsh run                        # Native Desktop (Win32 on Windows, GTK4 on Linux) — zero-login local-first
nsh run --target tui           # Terminal UI (ratatui)
nsh run --target web           # Browser Web UI (mandatory Supabase Cloud login)
nsh package --target web       # Static production Web bundle (.nsh/out/web)
nsh run --target ios           # iOS Companion (Touch UI + WaitingInput alerts)
nsh run --target android       # Android Companion (Touch UI + WaitingInput alerts)
```

---

## Docs
- `CLAUDE.md` — Engineering handbook & agent workflow
- `docs/architecture.md` — System architecture, `TaskItem` / `BoardConfig` schemas, RPC & collector specs
- `docs/roadmap.md` — Milestone plan (M0–M7)
- `docs/agent-install.md` — Guided installation runbook for humans & AI Agents (`scripts/install.sh`, `scripts/install.ps1`)
