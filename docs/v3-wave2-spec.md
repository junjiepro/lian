# Lian (涟) V3 Wave 2 — Technical Specification & Execution Contracts

> **Owner**: Lead Architect (`gemini-4-neon-cc-format`)
> **Implementers & Reviewers**: GPT-6.1 Sol subagents
> **Release target**: `v0.1.1` (do **not** bump version metadata between Waves)
> **Hard Microkernel Gates** (must remain green in `scripts/bench.sh`):
> - **Zero new Cargo crates** in `Cargo.toml` / `crates/*/Cargo.toml`.
> - Release `liand` < `6.0 MiB` (`6,291,456 B`), `lian` < `3.5 MiB`, idle RSS < `10 MiB`.
> - Full ordinary `lian hook` invocation (spawn + stdin + IPC) warm median < `1.00 ms`; raw UDS IPC median < `0.5 ms`, measured separately. The full-CLI limit was amended by the user on 2026-12-15, relaxed to `0.80 ms` and then `1.00 ms` on 2026-12-22; normal fire-and-forget hooks remain pre-Tokio synchronous.
> - Zero idle SQLite/WAL writes and zero idle WS frames over 60s.
> - All new JSON schema fields MUST be backward-compatible (`#[serde(default, skip_serializing_if = "...")]`).

---

## V3-W2.1: Compaction-Churn & Tool-Catalog-Bloat Guardrails + User-Authorized Stop

### 1. Config & Status Contract (`crates/liand/src/guardrails.rs`)
Extend `GuardrailsConfig` (all `#[serde(default)]`) and `GuardrailsStatus`:
- `compaction_churn_threshold: u8` — default `3` (valid range `1..=20`; `>= N` compaction events within `15 min` with zero intervening progress triggers alert).
- `tool_catalog_bloat_ratio: f32` — default `0.35` (valid range `0.10..=0.95`; triggers when `tool_catalog_tokens / context_max_tokens >= ratio`, or `tool_catalog_tokens >= 40_000` if max unknown, or `tool_count >= 60`).
- Support patching both via `PUT /v1/guardrails/config` and `lian guardrails config --compaction-threshold <N> --tool-bloat-ratio <F>`.

### 2. Compaction-Churn Detection
- **Compaction event sources**:
  - Claude Code hooks: `PreCompact` / `PostCompact` (also wire `PostCompact` into `lian setup claude-code` and `crates/liand/src/onboarding.rs`, keeping `async: true`, `timeout: 3`).
  - Hook/JSONL/OTLP markers: `hook_event_name`/`event`/`type` in `["PreCompact", "PostCompact", "context.compacted", "compaction", "compact_boundary"]` or `payload.type == "compact_boundary"`.
- **Progress signal (zero I/O on hot path)**:
  - Compute a lightweight progress fingerprint per task from `(artifacts.len(), last_artifact_id, file-mutating tool completions like Edit/Write/MultiEdit/NotebookEdit/apply_patch)`.
  - Whenever the fingerprint advances, reset the task's compaction-churn ring.
  - Keep `TaskGuard` compact (fixed `[u32; 4]` relative compaction timestamps; assert `size_of::<TaskGuard>() + 16 < 256`).
- **Decision Prompt (`guardrail:compaction_churn:{task_id}`)**:
  - Triggered when `>= compaction_churn_threshold` compactions occur in 15 min without progress.
  - Uses `publish_or_queue` so it NEVER overwrites an active user/permission decision.
  - Badge: `"Compaction"`, Severity: `Critical`, Status: `WaitingInput`.
  - Options:
    1. `distill_handoff` — `"Distill & hand off"` (`primary: true, danger: false`)
    2. `stop_process` — `"Stop process (SIGINT)"` (`primary: false, danger: true`) — included ONLY when the task carries a verifiable local `pid` + `procStart` (or verified local process identity).
    3. `focus` — `"Jump to terminal"` (`primary: false, danger: false`)
    4. `dismiss` — `"Dismiss alert"` (`primary: false, danger: false`)

### 3. Tool-Catalog-Bloat Detection
- Extract `AgentTelemetry.tool_catalog_tokens` and `AgentTelemetry.tool_count` in:
  - `crates/liand/src/collectors/claude_code.rs` (`update_telemetry`: `/tool_catalog_tokens`, `/mcp_tool_tokens`, `/tool_count`, or array length of `/tools` / `/payload/tools` / `/message/tools`).
  - `crates/liand/src/otlp.rs` (`gen_ai.usage.tool_catalog_tokens`, `gen_ai.request.tool_count`).
- When threshold exceeded (once per task unless reset/cleared):
  - Publish `DecisionPrompt` (`guardrail:tool_bloat:{task_id}`) via `publish_or_queue` with Severity `Warning` (non-critical), Badge `"Tool bloat"`, and clear evidence showing token count / % of window / tool count.
  - Options: `focus` (`"Jump to terminal"`), `dismiss` (`"Dismiss alert"`).

### 4. User-Authorized Safe Process Stop (`stop_process`)
- Add `stop_task_process(state: &AppState, task: &TaskItem) -> ActionResult` in `crates/liand/src/actions.rs`, callable via:
  - `POST /v1/tasks/{id}/actions/stop_process`
  - `POST /v1/decisions/{id}/resolve` with `option_id == "stop_process"` (also handle `option_id == "distill_handoff"` in `resolve_decision` by calling `state.context.distill_task`).
  - Also attach `stop_process` (`danger: true`) option to `guardrail:doom_loop` and `guardrail:cost_limit` when task has verified local `(pid, procStart)`.
- **Strict safety invariants**:
  - Local node only (remote nodes still obey existing peer/cloud action auth).
  - Reject `pid == 0`, `pid == 1`, `pid == std::process::id()`.
  - Verify `pidDomain` is local.
  - Verify `procStart` against live OS process start time (`/proc/{pid}/stat` field 22 on Linux; `sysinfo` `start_time()` on macOS/Windows). If `procStart` is missing or mismatched, refuse honestly (`ok: false`) — NEVER signal an unverified/recycled PID.
  - Unix: send `libc::SIGINT` (graceful Ctrl+C interrupt, never `SIGKILL`).
  - Windows: graceful console interrupt / `taskkill /PID <pid>` (no `/F`, `CREATE_NO_WINDOW`).
  - Record an audit entry and update `_meta.stopped_at` on success.
  - UI already prompts `AlertDialog` for any `danger: true` option/action across Desktop, HUD, TUI, and Mobile.

---

## V3-W2.2: Claude Code `PermissionRequest` Bidirectional Approval & Capability-Gated ACP Adapter

### 1. Pending Approval Registry (`crates/liand/src/approvals.rs`)
- Bounded in-memory registry (`DashMap<String, PendingApproval>`, max 64 concurrent waiters).
- `ApprovalVerdict`:
  - `Allow { updated_input: Option<Value> }`
  - `Deny { message: Option<String> }`
  - `FallbackTerminal`
- RAII `ApprovalGuard` removes the entry on drop (timeout, cancellation, client disconnect).

### 2. Claude Code Bidirectional `PermissionRequest` Flow
- New authenticated route: `POST /v1/hooks/claude-code/permission` (optional query `?timeout_secs=110`, clamped `1..=115`).
  - Registers a `PendingApproval` keyed by `decision_id = format!("perm:{session_id}:{}", short_id)`.
  - Upserts the Claude Code task with `status: WaitingInput`, `decision` having:
    - `approve` (`"Approve"`, `primary: true, danger: false`)
    - `deny` (`"Deny"`, `primary: false, danger: true`)
    - `focus` (`"Jump to terminal"`, `primary: false, danger: false`)
    - `dismiss` (`"Handle in terminal"`, `primary: false, danger: false`)
  - Marks `payload["_meta"]["bidirectional_approval"] = true` and `payload["_meta"]["approval_expires_at"] = expires_at`.
  - Awaits verdict, timeout, or daemon shutdown cancel token:
    - `Allow` → HTTP 200: `{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"allow"}}}` (including `updatedInput` if provided).
    - `Deny { message }` → HTTP 200: `{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"deny","message":...}}}`.
    - `FallbackTerminal` / timeout / shutdown → HTTP 200: `{}` (so Claude Code immediately falls back to its native terminal prompt and NEVER hangs).
- `resolve_decision` (`crates/liand/src/api.rs`):
  - If `decision_id` is in `state.approvals`:
    - `approve` / `allow` → send `ApprovalVerdict::Allow`, clear decision, set `Running`, `_meta.decision_resolution = "approved"`.
    - `deny` / `reject` → send `ApprovalVerdict::Deny { message: req.note }`, clear decision, set `Idle`, `_meta.decision_resolution = "denied"`.
    - `dismiss` → send `ApprovalVerdict::FallbackTerminal`, clear decision, set `_meta.decision_resolution = "fallback_terminal"`.
    - `focus` → focus terminal WITHOUT resolving/dropping the pending approval (preserves Wave 1C truth contract).
- CLI `lian hook claude-code --wait [--timeout-secs <N>]`:
  - Keep normal `lian hook <provider>` (no `--wait`) 100% untouched on the pre-Tokio fire-and-forget path; full warm invocation median must remain `<1.00ms`, with the separate raw UDS IPC median gate still `<0.5ms`.
  - When `--wait` is passed, read stdin JSON, POST to `/v1/hooks/claude-code/permission?timeout_secs=<N>`, write returned JSON to stdout, exit `0`. If `liand` is offline or unreachable, write `{}\n` and exit `0` immediately (<5ms).
- `lian setup claude-code [--passive-permissions]`:
  - By default (unless `--passive-permissions` is passed), configure `PermissionRequest` with `command: "... hook claude-code --wait --timeout-secs 115"`, `async: false`, `timeout: 120` (all other events stay `async: true`, `timeout: 3`, plus `PostCompact`).
  - Keep `crates/liand/src/onboarding.rs` consistent.

### 3. Capability-Gated ACP v1.25+ Adapter (`crates/liand/src/collectors/acp.rs`)
- Zero external ACP crates; pure JSON-RPC 2.0 over `serde_json`.
- Typed `AcpCapabilities` (stored in `payload["acp_capabilities"]` and returned by `GET /v1/acp/sessions`):
  - `protocol_version: Option<String>`, `load_session: bool`, `list: bool`, `fork: bool`, `resume: bool`, `rewind: bool`, `quota: bool`.
- Two clean integration modes:
  1. **Event-Push Hook**: `POST /v1/hooks/acp` (and `lian hook acp`) ingests ACP JSON-RPC 2.0 messages (`initialize` result capabilities, `session/update`, `session/quota`, `session/request_permission`), mapping sessions to `source_id: "acp"`, `kind: "agent.session"`.
  2. **Managed Stdio ACP Bridge**: `POST /v1/acp/connect` (`{ id, name, command, args, cwd }`, argv-only, `kill_on_drop(true)`, bounded stdio, max 8 sessions) spawns an ACP-compliant agent, sends JSON-RPC `initialize`, parses `agentCapabilities`, and **ONLY registers `TaskAction`s for capabilities the agent explicitly advertises**:
     - `acp_rewind` (`"Rewind"`, `danger: true`) iff `capabilities.rewind`
     - `acp_fork` (`"Fork session"`, `danger: false`) iff `capabilities.fork`
     - `acp_resume` (`"Resume"`, `danger: false`) iff `capabilities.resume`
  - Handles incoming `session/request_permission` requests through `state.approvals` and writes back the ACP JSON-RPC permission response (`{ "outcome": { "outcome": "selected", "optionId": "..." } }` or `{ "outcome": { "outcome": "cancelled" } }`).
  - Invoking an unadvertised capability (`POST /v1/tasks/{id}/actions/acp_rewind`, etc.) MUST return `ActionResult { ok: false, message: "Agent does not advertise ACP capability ..." }`.

---

## V3-W2.3: Transcript-Grounded Context Handoff & Shareable Redacted Receipt (`lian receipt`)

### 1. Secret & PII Redaction Engine (`crates/lian-core/src/redact.rs`)
- Zero regex crate; fast deterministic byte/token scanner shared between `liand` and `lian-cli`.
- Redacts:
  - API keys & tokens (`sk-`, `sk-ant-`, `sk-proj-`, `ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_`, `github_pat_`, `glpat-`, `xoxb-`, `xoxp-`, `AKIA`, `ASIA`, `AIza`, `sbp_`, `sb_secret_`, `npm_`, `pypi-`, 3-part `eyJ...` JWTs) → `[REDACTED:token]`
  - `Authorization: Bearer ...` / `Basic ...` → `Authorization: Bearer [REDACTED:auth]`
  - Env/config secret assignments (`API_KEY=`, `SECRET=`, `TOKEN=`, `PASSWORD=`, `PRIVATE_KEY=` with values ≥ 8 chars) → `KEY=[REDACTED:secret]`
  - PEM private key blocks (`-----BEGIN ... PRIVATE KEY-----` … `-----END ... PRIVATE KEY-----`) → `[REDACTED:private_key]`
  - URL credentials (`scheme://user:pass@host`) → `scheme://[REDACTED:credentials]@host`
  - Optional home-path anonymization (`/Users/<user>/`, `/home/<user>/`, `/data/home/`, `C:\Users\<user>\`) → `~/` (or `~\`)
- Returns `(String, RedactionReport { count: usize, categories: Vec<String> })`.

### 2. Transcript-Grounded `ContextCapsule` Distillation (`crates/lian-core/src/context.rs`, `crates/liand/src/context.rs`)
- Extend `ContextCapsule` (all `#[serde(default, skip_serializing_if = "Vec::is_empty")]`):
  - `constraints: Vec<String>` (max 16)
  - `rejected_paths: Vec<String>` (max 16)
  - `test_verdicts: Vec<String>` (max 16)
  - `diff_hunks: Vec<String>` (bounded to 16 KiB total)
- In `ContextManager::distill_task`:
  - Locate transcript file from `task.payload["session_file"]`, `task.payload["transcript_path"]`, `~/.claude/projects/*/<session_id>.jsonl`, `~/.claude/sessions/<session_id>.jsonl`, or `~/.codex/sessions/**/<session_id>*.jsonl` (or OpenCode SQLite last 40 messages).
  - Tail-read at most `256 KiB` (never OOM on huge transcripts).
  - Extract real goal (if `req.goal` omitted), user constraints, failed tool/command attempts (`rejected_paths`), and test/build/check command outcomes (`test_verdicts`).
  - Run bounded `git diff --unified=2 --no-color` in `repo_root` (max 16 KiB) and redact secrets before storing into `diff_hunks`.
  - Render non-empty new sections in `ContextCapsule::to_markdown()` without breaking existing minimal/snapshot assertions.

### 3. Shareable Proof / Handoff Receipt (`POST /v1/receipts`, `lian receipt`, UI)
- Core types (`crates/lian-core/src/context.rs`): `ReceiptFormat` (`markdown | pr | json`), `CreateReceiptRequest`, `ReceiptResult`.
- Daemon route `POST /v1/receipts` (authenticated):
  - Distills or loads capsule, runs `redact_text` across every exported field, returns `ReceiptResult` with clean PR-ready Markdown (collapsible `<details>` diff for `pr` format) and truthful `redactions_applied` + `redaction_categories`.
- CLI `lian receipt <task_id> [--capsule <id>] [--format markdown|pr|json] [--no-diff] [--keep-paths] [--out <file>] [--json]`.
- UI (`app/src/widgets/HandoffMenu.tsx` + `app/src/store/daemon.ts` + locales): add a `"Copy redacted receipt"` action calling `POST /v1/receipts` and copying to clipboard with toast reporting redaction count.

---

## V3-W2.4: Cross-Platform Deep Focus (`crates/liand/src/focus.rs` + `crates/lian-cli/src/wrap.rs`)

### 1. Terminal Hint Capture
- Populate `TerminalHint` (`tty`, `wt_session`, `iterm_session_id`, `wezterm_pane`, `kitty_window_id`, `wsl_distro`) in `crates/lian-cli/src/wrap.rs` and `crates/liand/src/collectors/claude_code.rs` (`update_telemetry`).
- Keep `crates/liand/src/focus.rs` reading both `task.telemetry.terminal_hint` and `task.payload` fallbacks.

### 2. Windows Native Foreground Transfer
- Replace PowerShell `Add-Type` C# script in `crates/liand/src/focus.rs` (`#[cfg(target_os = "windows")]`) with direct `extern "system"` Win32 FFI (`user32.dll` + `kernel32.dll`):
  - Fast PID ancestry via `CreateToolhelp32Snapshot` / `Process32FirstW` / `Process32NextW`.
  - Window matching via `EnumWindows`, `IsWindowVisible`, `GetWindowThreadProcessId`, `GetWindowTextW`, `GetClassNameW` (ranking HWND → PID ancestry → `WT_SESSION`/title/CWD → app/WindowsTerminal class).
  - Restore minimized (`IsIconic` → `ShowWindow(hwnd, SW_RESTORE)`), attach foreground thread input (`GetForegroundWindow` → `GetWindowThreadProcessId` → `AttachThreadInput`), call `BringWindowToTop` + `SetForegroundWindow`, detach cleanly.
- In `crates/lian-cli/src/main.rs` (`#[cfg(target_os = "windows")]`): when invoking `lian action <id> focus`, call `AllowSetForegroundWindow(daemon_pid)` (from `daemon.json`) before sending the HTTP request so `liand` inherits foreground activation rights!

### 3. WSL2 ↔ Windows Terminal Bridge (Linux `focus.rs`)
- Detect WSL2 (`WSL_INTEROP` / `WSL_DISTRO_NAME` / `/proc/version` containing `microsoft`, cached in `OnceLock`).
- When running inside WSL2:
  - Select `tmux` pane first if `tmux_pane` present.
  - Try `wezterm.exe` if `wezterm_pane` / WezTerm detected.
  - Otherwise invoke host `powershell.exe` (resolved via PATH or `/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe`) passing match values strictly via environment variables (`LIAN_FOCUS_TITLE`, `LIAN_FOCUS_APP`, `LIAN_FOCUS_DISTRO`, `LIAN_FOCUS_WT_SESSION`, never string-interpolating untrusted values into PowerShell code!) to focus the matching Windows Terminal / VS Code / Cursor window.

### 4. Linux GNOME / KDE / wlroots Wayland + Cross-Platform Multiplexers
- Run cross-platform `wezterm cli activate-pane` (when `wezterm_pane` set) and `kitty @ focus-window` (when `kitty_window_id` set) BEFORE raising the outer window on both Linux and macOS.
- Add Linux Wayland compositor support in `platform_focus`:
  - Hyprland (`hyprctl`), Sway (`swaymsg`), Niri (`NIRI_SOCKET` → `niri msg --json windows` + `niri msg action focus-window --id`).
  - KDE Plasma Wayland: `kdotool` (`search --pid` / `--name` / `--class` + `windowactivate`).
  - GNOME Wayland: safe D-Bus Window Calls extension (`gdbus call --session --dest org.gnome.Shell --object-path /org/gnome/Shell/Extensions/Windows --method org.gnome.Shell.Extensions.Windows.List` + `Activate`, NEVER `Shell.Eval`).
  - Generic wlroots fallback: `wlrctl toplevel focus`.
  - X11 / XWayland fallback: `wmctrl` / `xdotool`.

### 5. macOS Per-Tab Focus (`#[cfg(target_os = "macos")]`)
- Pass all target strings to `osascript` via `on run argv` arguments (`-- <arg1> <arg2>`) — zero AppleScript injection!
- **iTerm2**: iterate `windows` → `tabs` → `sessions`, match by `iterm_session_id` (`unique ID` contains GUID), `tty`, or `name`/title; select tab + session, set window index to 1, activate.
- **Terminal.app**: iterate `windows` → `tabs`, match by `tty` or `custom title` / `name`; set `selected of t to true`, `set frontmost of w to true`, activate.
- **WezTerm / Kitty**: use `wezterm_pane` / `kitty_window_id` first, then fall back to list/PID/CWD matching and activate bundle.
