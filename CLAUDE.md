# Lian (涟) — Project Engineering Handbook

Lian is a local-first, high-performance, plugin-driven **Task & Agent Status Hub** built with **Rust** (`liand` daemon + `lian` CLI) and **Native Shell (`nsh.dev`)** (Desktop / TUI / Mobile / Web), with optional **Supabase** cloud sync.

## 1. Agent Division of Labor

| Role | Model / Setup | Responsibilities |
| :--- | :--- | :--- |
| **Lead / Architect / UI Designer** | `claude code + gemini-4-neno-cc-format` | Architecture, data/RPC contracts, NSH design system & UI layouts, task breakdown (`docs/roadmap.md`), review & course correction |
| **Implementation Engineer** | `claude code + gpt-6.1-sol` | Implementing scoped tasks across Rust crates and NSH UI following `docs/architecture.md` and `docs/roadmap.md` |

### Handoff Rules
- Lead Agent breaks work into crisp, self-contained tasks with exact target files and a minimal runnable acceptance check.
- Implementation Agent follows existing schemas/contracts in `docs/architecture.md` strictly; if a contract needs changing, flag it clearly rather than silently diverging.

## 2. Core Engineering Principles (Strictly Enforced)

1. **Runnable-First (可运行优先)**: Prioritize end-to-end working vertical slices over premature abstractions. Every milestone must compile and run cleanly on real data.
2. **High-Performance-First (高性能优先)**:
   - Low idle CPU & memory for `liand` background daemon.
   - Event/Hook push + incremental updates over brute-force polling wherever possible.
   - Use Rust for daemon, collectors, storage, IPC, and CLI; keep NSH UI layer thin and reactive.
3. **No Over-Testing / No Busywork (禁止过度测试与多余仪式)**:
   - Do **not** write bloated unit-test suites, mocks-of-mocks, or redundant test boilerplate.
   - Verification means: `cargo check` / `nsh check`, targeted smoke tests only where parsing/protocol bugs are tricky, and **running the real binary/app** to confirm behavior.
4. **Windows & Linux First**: M1 targets **Windows** and **Linux** (Desktop + TUI + CLI). Avoid Unix-only assumptions in core transport/process code without a clean Windows path (e.g., loopback WS/HTTP or named pipe alongside Unix socket).

## 3. Installed Project Skills

Check `.claude/skills/` before writing NSH or Supabase code:
- `nsh` — Native Shell runtime, TSX/Rust/mixed modes, reactivity, components, `nsh` CLI.
- `nsh-design-guides` — Normative NSH UI/UX, theme tokens, `src/ui/` layer, density & motion rules (Lead Agent uses this when designing UI; Implementation Agent follows the established `src/ui/` tokens & components).
- `supabase` & `supabase-postgres-best-practices` — Used in M4 for Auth, RLS, Postgres schema, and Realtime Broadcast.

## 4. Target Monorepo Layout

```text
lian/
├── Cargo.toml                 # Rust workspace root
├── CLAUDE.md                  # This handbook
├── docs/
│   ├── architecture.md        # System architecture, schemas, RPC & collector specs
│   └── roadmap.md             # Milestone plan & Lead/Impl task breakdown
├── crates/
│   ├── lian-core/             # Shared types: TaskItem, BoardConfig, PluginManifest, RPC frames
│   ├── liand/                 # Background daemon: SQLite, collectors, hook receiver, IPC/WS, sync
│   └── lian-cli/              # `lian` CLI binary (human + Agent JSON/NDJSON + `lian hook`)
├── plugins/                   # Built-in declarative L1 plugins (claude-code, codex, orca, docker, sysinfo)
└── app/                       # Native Shell (NSH) UI app (Desktop Tray/Float/Dashboard + TUI + Mobile + Web)
    ├── nsh.json
    ├── App.tsx
    └── src/
        ├── ui/                # Theme tokens + styled wrappers over nsh/base
        ├── store/             # Reactive store connected to liand WS
        ├── windows/           # TrayPopup, FloatingHud, Dashboard
        └── widgets/           # Badge, Compact, Detail renderers
```

## 5. Primary Phase 1 Goal

Make Lian immediately useful daily on **Windows + Linux** for monitoring:
1. **Claude Code** (Hooks + session fallback)
2. **Codex** (Notify hook + session log watcher)
3. **Orca (`orca.dev`)** (Passive local state/hook adapter + parent-child deduplication with Claude Code / Codex)
4. **Generic CLI sources** (`docker info`, `top`/built-in `sysinfo`, arbitrary commands)

Exposed through:
- Background `liand` daemon (no login required)
- Multi-board configuration with `hidden / badge / compact / detail` display levels
- **Tray / Status Bar**, **Lightweight Floating HUD (浮窗)**, **Standalone Dashboard**, **TUI**, and **Agent-ready CLI**
