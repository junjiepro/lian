# Lian (涟) V3 Strategy — 10K-Star Hardening, Protocol Bets & Breakout Plan

> **Authoritative Lead Strategy** · Baseline date: **2026-12-14** (`v0.1.1` local workspace, `v0.1.0` published release, 0 GitHub stars)
> **Scope**: Synthesizes internal Rust/UI forensic audits and `last30days` developer ecosystem + competitive intelligence (Nov 14 – Dec 14, 2026) into an executable plan to reach 10,000+ GitHub stars.
> **Release plan**: All tracks, Waves, and launch phases contribute to the single full **`v0.1.1`** target in [`roadmap.md`](roadmap.md); they are work stages, not successive version releases. Do not bump versions between Waves. Existing `0.1.1` workspace metadata and local milestone/archive acceptance are not proof that the full release is complete or published. The full `v0.1.1` is ready only after **every roadmap item is completed and accepted**, not after Wave 1 alone.

---

## 1. Ground Truth & Strategic Diagnosis

### 1.1 Internal Baseline
- **Strong microkernel foundation**: 29,424 LOC Rust + 9,801 LOC NSH UI; `cargo check --workspace --locked` and `nsh check` pass cleanly; `liand` runs at 5.80 MB binary / 8.55 MB idle RSS / 0.058 ms UDS hook latency.
- **Critical product-truth gaps blocking adoption**:
  1. **Release mismatch**: Published `v0.1.0` Linux combined archive omits `desktop/`, `tui/`, and `spaces/`, causing `lian ui` to fail immediately after following README's primary install command.
  2. **Paper-thin breadth**: Out of 19 audited backend subsystems, 0 are battle-tested, 13 are functional-but-brittle, and 6 are thin stubs (OpenCode SQLite `opencode.db` unparsed, Gemini CLI `$set` JSONL tail drops session content, Cursor ignores >128 KiB blobs, Aider ignores repo-local history, LCP distillation lacks transcript/diff content, Explore cannot fetch remote packages).
  3. **Trust-breaking UX bugs**: Clicking "Jump to terminal" (`focus`) on a Claude/Codex blocking prompt clears the `DecisionPrompt` and falsely marks the task `Running`; all 8 bundled Space extractors run simultaneously on every completion, manufacturing 7–8 inferred artifacts with no real diff/URI; `${space.repo_path}` is passed as a literal directory string.
  4. **7 P1 trust-boundary flaws**: Local Web `GET /` Host-only auth cookie, MCP `action_id` path traversal (`../../../system/shutdown`), `/tmp/lian-upgrade-<pid>` TOCTOU staging dir, public Supabase Realtime Broadcast (`private: true` missing), unauthenticated Mesh server & frames on plain WS, plus long-running OOM/retention risks (unbounded CLI stdout/stream lines, 64 MiB WS frames, unbounded retained tasks/artifacts, 128-item OTLP replay ring double-charging 129-item batches).

### 1.2 External Competitive Reality (Dec 2026)
- **Red-ocean orchestrators**: OpenCode (232k★), Orca (179k★, Dec 10 added in-conversation agent switching), Paperclip (121k★), oh-my-claudecode (41k★), cmux (29k★, macOS-only), Vibe Kanban (29k★, Bloop shut down Apr 2026), Paseo (28k★), ccusage (20k★), Gas Town (19k★), Paradev/Superset (17k★, no Windows desktop), Agent Orchestrator (16k★), Omnigent (12k★).
- **Commoditized by first-party platforms**: Claude Code Desktop/Remote Control/Channels, Codex App/worktrees, Cursor 2.0/Multiplayer, and GitHub Agent HQ (native Claude + Codex) have commoditized single-vendor monitors, worktree managers, and generic dashboards.
- **High-signal pain points (`last30days`)**:
  - Unreliable approval consent lifecycles (`openai/codex#62294`)
  - Review surfaces hiding real filesystem diffs (`openai/codex#63818`)
  - Infinite compaction loops & fixed tool-catalog token bloat (`openai/codex#61679`, `anthropics/claude-code#113413`)
  - Developer pushback against fragile wrappers and prompt/MCP injection (*"No prompt or MCP injection"*, *"It all seems quite fragile"*)
  - **OpenTelemetry GenAI v0.1.0** (Nov 21, 2026) breaking metric renames + **ACP Rust v1.25.0** (Dec 11, 2026) session capabilities.

---

## 2. Repositioning Wedge & Strategic Pruning

### Hero Positioning (Single-Sentence Wedge)
> **Stop hunting for the agent that needs you.**
> Lian is the zero-migration, native **Attention & Proof Inbox** for the coding agents and terminal jobs you already run — across **Windows, Linux, macOS, and SSH**.

### Defensible Whitespace
1. **Windows + Linux + SSH Native First**: `cmux`, `Conductor`, and `Paradev` are macOS-only/macOS-first. Lian delivers `<10 MB` native Rust + NSH Desktop, Floating HUD, and `btop`-grade SSH TUI without Electron.
2. **Zero-Migration, Zero-Injection Passive Supervision + Ordinary Jobs**: Keep official Claude Code, Codex, OpenCode, Gemini CLI, Cursor, terminal, and subscriptions untouched — unified alongside `cargo build`, Docker, tests, and GPU training via `lian wrap`.
3. **Authoritative Consent + Real Git Proofs + Cross-Vendor Continuity**: Solve the three sharpest Dec 2026 bottlenecks together.

### Deliberate Pruning (Do Less, Go 10× Deeper)
- Demote **Space Marketplace & AI Remix** from headline pitch to experimental power-user features; focus on **3 complete, truthful Workflow Packs** (`agent-inbox-calm`, `pr-review-studio`, `dev-ports-guard` / long-job watch).
- Drop above-the-fold acronym overload (`LCP`, `Control Plane`, `NSH`) in favor of plain verbs: **Spot blockers → Review real diffs → Switch agents without re-explaining**.
- State security properties truthfully: Space `exec` allowlist is an application-level argv approval list (not an OS container sandbox); guardrails are advisory alerts unless explicit user-approved process stop is triggered.

---

## 3. Three Parallel Strategic Tracks

### Track 1: Hardening & Product Truth (Wave 1 — `v0.1.1` Hardening Gate)
1. **Wave 1A — Zero-Trust Security Hardening**:
   - **Local Web auth**: Stop minting auth cookie from `GET /` `Host` header alone. Require a one-time short-lived bootstrap token (`POST /api/bootstrap` or `/?bootstrap=<one-time-token>` issued by `lian ui --web` / local daemon token exchange), enforce Host + Origin checks on Cookie-authenticated `/v1/ws` as well as REST.
   - **MCP boundary**: Strictly validate and percent-encode `task_id` / `action_id` path segments in `crates/lian-cli/src/mcp.rs`; forbid `/`, `..`, `\`, control chars.
   - **Upgrade staging**: Use a `0700` user-private directory under Lian's data/cache dir with cryptographically random suffix (`create_new`), never predictable `/tmp/lian-upgrade-<pid>`.
   - **Supabase Realtime privacy & Cloud hygiene**: Pass `private: true` when joining Broadcast channels + ship SQL migration adding Realtime Authorization RLS on `realtime.messages`; reject non-loopback `http://` Supabase URLs; deduplicate Broadcast + durable queue actions by `action_id`; verify task `node_id` ownership on Broadcast remove/upsert.
   - **Mesh mutual auth**: Require server Ed25519 signature over client nonce during `/v1/peer/ws` handshake and HMAC/Ed25519 or sequence-bound authentication for remote action frames; isolate remote task IDs so a peer cannot overwrite local or other-peer tasks.
   - **SecretStore & Release signing**: Implement real Windows DPAPI (`CryptProtectData`) storage in `secrets.rs`, never delete legacy secrets on persistence error, and fail release assembly when signing config is partial/mismatched.

2. **Wave 1B — Long-Run Endurance & Battle-Tested Collectors**:
   - **Hard resource caps**: Cap CLI poll stdout/stderr (256 KiB) and stream line buffer (64 KiB); terminate stream task status cleanly on EOF/crash; cap WS frames at 1 MiB + connection quota + write deadline; add retention/pruning bounds for SQLite/tasks/artifacts/capsules + cascade-clean auxiliary maps on `remove_task`; expand OTLP replay dedup window beyond 128 items (e.g., 4,096 LRU/ring) + accept OTel GenAI v0.1.0 metric names alongside legacy names; protect unresolved user/permission decisions from being overwritten by guardrail alerts.
   - **Collector reality fixes**:
     - `claude_code.rs`: Merge/preserve `payload.pid` and `procStart` across hook updates; validate PID liveness with `(pid, procStart)`.
     - `codex.rs`: Age stale hook statuses; widen initial `session_meta` peek (≥ 64 KiB).
     - `orca.rs`: Age sessions even when DB mtime is unchanged; reconcile and remove deleted DB rows.
     - `sysinfo_col.rs` / `mod.rs`: Guarantee initial sample + low-frequency summary updates even without `WsTier::Detail` subscribers.
     - `opencode.rs`: Read-only SQLite discovery for `~/.local/share/opencode/opencode.db` (fallback to legacy JSON dirs).
     - `gemini.rs`: Scan non-`$set` JSONL records to preserve `sessionId` and message summary.
     - `cursor.rs`: Order by activity/updated timestamp and safely handle >128 KiB blobs via bounded prefix/tail extraction.
     - `aider.rs`: Discover repo-local `.aider.chat.history.md` from active git roots / watched workspaces.

3. **Wave 1C — UX Truth, Real Diff Proofs & Release Integrity**:
   - **Decision Consent Contract**:
     - `POST /v1/decisions/:id/resolve` with `option_id == "focus"` (or kind `open_terminal`) focuses the terminal and records `focused_at` metadata **without** clearing `task.decision` or transitioning `WaitingInput` → `Running`.
     - Explicit `dismiss` marks alert dismissed (`_meta.decision_resolution = "dismissed"`); authoritative resolution waits for provider event or explicit bidirectional approval acknowledgement.
   - **Artifact & Space Truth Contract**:
     - Execute Space extractors **only** for enabled/bound Spaces; require concrete evidence (real diff/URI/check result) instead of emitting blank inferred cards; refresh inferred summaries on updates; implement real `${space.repo_path}` variable interpolation; remove 250 ms idle polling loop in `spaces.rs`.
     - Add authenticated `GET /v1/artifacts/file?task_id=...&artifact_id=...` image/preview bridge for Local Web and unify `artifact.uri` path resolution.
     - Write unique per-handoff Markdown files (`.lian-handoffs/<id>.md` or data-dir handoffs) and return command/stdout/stderr/exit status honestly.
   - **Cross-Surface UI Polish (`app/`)**:
     - `ArtifactCard`: Syntax-colored unified diff lines (`+`/`-`/`@@`), clean Markdown preview rendering, authenticated image URL resolution on Local Web, and `{taskId, artifactId}` identity preserved across `CompareBar`, `Dashboard`, and `MobileCompanion`.
     - `FloatingHud`: Share danger confirmation policy with Mobile/TUI; keep direct action affordance consistent.
     - `MobileCompanion`: Subscribe to remote-action feedback toast signal so execution failures surface visibly.
     - `OnboardingWizard`: Display 3 truthful stages (**Configured → Receiving Events → First Proof Received**) + one-click safe sample (`lian wrap --threshold-secs 0` or daemon sample emit).
     - `HandoffMenu` & `TerminalDashboard`: Surface prepared handoff packet path, command, and launch status cleanly.

### Track 2: Future Protocol & Workflow Bets (Wave 2 — `v0.1.1`)
1. **OTel GenAI v0.1.0 + Compaction-Churn & Tool-Catalog-Bloat Guardrails**: Full v0.1.0 metric/span compatibility + detect repeated compaction with zero diff progress + high fixed-tool overhead + explicit user-approved process stop (`SIGINT`).
2. **Bidirectional Native Approval + ACP v1.25+ Adapter**: Claude Code `PermissionRequest` bidirectional hook channel + capability-gated ACP Rust integration (rewind/fork/quota where supported).
3. **Transcript-Grounded Handoff + Redacted Proof/Handoff Receipt (`lian receipt`)**: Extract real constraints, rejected paths, diff hunks, and test verdicts from transcripts; generate shareable PR/social receipts.
4. **Full Windows/Wayland/WSL2 Deep Focus**: UI-side `AllowSetForegroundWindow` handoff on Windows, WSL2 ↔ Windows Terminal bridge, GNOME/KDE Wayland activation, and macOS per-tab focus.

### Track 3: 10K-Star Distribution & Growth Flywheel (Wave 3 — `v0.1.1`)
1. **Published Package Managers**: Real `junjiepro/homebrew-tap`, Scoop bucket, Winget manifest PR, `cargo-binstall` assets, AUR `lian-bin`, persistent POSIX PATH + native desktop launchers + clean `lian uninstall` with hook rollback.
2. **Native Scenario README**: Actual project UI screenshots directly in both READMEs, with Light/Dark variants, honest synthetic-fixture labels, explicit alias/path redactions and source provenance; one recommended install command per OS, zero unverified template claims. **2026-12-17 clarification:** the complete interaction-chain demo belongs to the later video implementation; neither it nor video is a current screenshot-delivery gate.
3. **Embedded Ecosystem Distribution**: Publish lightweight Claude Code Plugin (`lian-inbox`), OpenCode plugin, and `lian receipt` PR-ready artifact sharing.
4. **Phased Launch Choreography**:
   - **Phase 0 (Weeks 1–4, `v0.1.1` candidate)**: Verify complete current-source combined candidate + zero P1 security/truth defects; the full release waits for every remaining roadmap item.
   - **Phase 1 (Weeks 5–6, `v0.1.1`)**: 20 multi-agent design partners (Win/Linux/macOS/SSH), gate on >40% Day-7 retention.
   - **Phase 2 (Weeks 7–10, `v0.1.1`, Target 1.5k–3k★)**: Show HN (*"Show HN: Lian – A quiet, 8MB Rust inbox for Claude Code, Codex, and your terminal"*), reviewed native image cards for X, targeted Reddit, V2EX/掘金/B站/阮一峰周刊. Posting still requires separate authorization; a 20s video may follow as a separately verified extension.
   - **Phase 3 (Months 3–6, `v0.1.1`, Target 10k★)**: Compounding waves on Bidirectional Approval + Compaction Guardrails, Cross-Agent Handoff Receipts, and ACP + curated community Workflow Packs.
