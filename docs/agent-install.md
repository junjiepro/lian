# Lian (涟) — Human & AI Agent Installation Guide

> **For AI Agents (Claude Code, Codex, OpenCode, Orca)**: Follow the **Agent Quick Path** below. Every step is non-interactive, idempotent, and outputs structured JSON — never hang on TTY prompts.

---

## 1. One-Liner Hosted Install (Recommended after Deployment)

Every deployed **Lian Cloud Web** site (or GitHub raw URL) serves the installers directly:

- **Linux / macOS (Human interactive)**:
  ```sh
  curl -fsSL https://<your-lian-web>/install.sh | sh
  ```
- **Linux / macOS (AI Agent — zero prompts, JSON output)**:
  ```sh
  curl -fsSL https://<your-lian-web>/install.sh | sh -s -- --non-interactive --setup-hooks --start --json
  ```
- **Windows PowerShell (Human interactive)**:
  ```powershell
  irm https://<your-lian-web>/install.ps1 | iex
  ```
- **Windows PowerShell (AI Agent — zero prompts, JSON output)**:
  ```powershell
  & ([scriptblock]::Create((irm https://<your-lian-web>/install.ps1))) -NonInteractive -SetupHooks -Start -Json
  ```
- **AI Agent Runbook URL**: `https://<your-lian-web>/install.md` (same document as `docs/agent-install.md`).

---

## 2. Agent Quick Path from Local Checkout (Deterministic, Zero Prompts)

### Step 1 — Run the Installer (`--non-interactive --json`)

- **Linux / macOS**:
  ```sh
  sh scripts/install.sh --non-interactive --setup-hooks --start --json
  ```
  *(To install from a GitHub Release instead of a local checkout, add `--from-release --repo <owner/repo>`.)*

- **Windows (PowerShell)**:
  ```powershell
  pwsh -ExecutionPolicy Bypass -File scripts/install.ps1 -NonInteractive -SetupHooks -Start -Json
  ```

Inspect the JSON output:
- Verify `"ok": true` and `"configured.daemon_running": true`.
- Note `"paths.lian"` (e.g. `~/.local/bin/lian` or `%LOCALAPPDATA%\Lian\bin\lian.exe`).

### Step 2 — Verify Daemon Health & Live Collectors

```bash
lian daemon status
lian status --json
```

Expected: `daemon status` reports `online` on `http://127.0.0.1:47291`, and `status --json` returns a JSON array of live `TaskItem`s (`sysinfo`, detected Claude Code / Codex / Orca sessions, Docker if running).

### Step 3 — (Optional) Register Lian as an MCP Server

Allow AI Agents to inspect waiting tasks, emit custom progress, and invoke whitelisted actions directly via stdio MCP (`lian mcp`):

- **Claude Code (`~/.claude.json` or project `.mcp.json`)**:
  ```json
  {
    "mcpServers": {
      "lian": {
        "command": "lian",
        "args": ["mcp"]
      }
    }
  }
  ```
- **Available MCP tools**: `lian_list_tasks`, `lian_waiting_tasks`, `lian_emit_task`, `lian_list_nodes`, `lian_invoke_action`.

### Step 4 — (Optional) Connect to Lian Cloud

Only perform this step if the user explicitly asks to enable cloud sync or supplies a Cloud Web URL / Supabase project:

```bash
# Preferred (M5+): auto-discover Supabase config from a deployed Lian Cloud Web URL
lian cloud login --web-url <CLOUD_WEB_URL> --email <EMAIL> --password <PASSWORD>

# Direct Supabase project (works today in M4):
LIAN_SUPABASE_URL="https://<project-ref>.supabase.co" \
LIAN_SUPABASE_ANON_KEY="<publishable-or-anon-key>" \
lian cloud login --email <EMAIL> --password <PASSWORD>

# Verify sync:
lian cloud status
```

> **Security rule for AI Agents**: Never print, log, or commit user passwords, access tokens, or `service_role` keys.

---

## 2. Human Quick Start (Interactive Wizard)

Run without `--non-interactive` to launch the guided prompt wizard that auto-detects Claude Code, Codex, Orca, Docker, and `nsh`:

- **Linux / macOS**:
  ```bash
  bash scripts/install.sh
  ```
- **Windows (PowerShell)**:
  ```powershell
  pwsh -ExecutionPolicy Bypass -File scripts\install.ps1
  ```

### Useful Optional Flags

| Flag (Linux/macOS) | Flag (Windows) | Effect |
| :--- | :--- | :--- |
| `--dry-run` | `-DryRun` | Preview every action without modifying files |
| `--autostart` | `-Autostart` | Start `liand` automatically on login (`systemd --user` / LaunchAgent / Startup) |
| `--with-web` | `-WithWeb` | Package/install the Local Web bundle into `~/.lian/web` |
| `--setup-hooks` | `-SetupHooks` | Auto-wire Claude Code (`~/.claude/settings.json`) & Codex (`~/.codex/config.toml`) hooks |
| `--cloud-web-url <url>` | `-CloudWebUrl <url>` | Pre-fill the Cloud Web URL in onboarding hints |
| `--non-interactive --json` | `-NonInteractive -Json` | Machine-readable output for AI Agents & CI |

---

## 3. Desktop / TUI / Mobile UI (Native Shell)

After `liand` is running, launch any UI surface from `app/`:

```bash
cd app
nsh run                  # Native Desktop (Tray + Floating HUD + Dashboard) — zero login
nsh run --target tui     # Terminal UI
nsh run --target web     # Web UI
```
