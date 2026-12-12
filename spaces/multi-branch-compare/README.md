# Multi-Branch Compare

Watches parallel Claude Code, Codex, and Orca tasks. Surfaces `diff_summary`
artifacts on `succeeded` and `waiting_input` in the side-by-side branch comparison
layout. Repository and branch labels come from observed task and LCP metadata.
Running work stays collapsed.

**Action:** `Compare with Claude Code` hands selected diffs to installed local
Claude Code for a recommendation and blocker report. It requests no merge,
branch deletion, or file changes.

**Permissions:** Observe `claude-code`, `codex`, and `orca`; read-only Git access;
notifications for artifacts, decisions, and guardrails. No network hosts or
execution grants (`exec = []`). The Space does not spawn branch commands.

## AI Remix examples

- "Filter parallel agents to tasks tagged repo:lian and add screenshot artifacts for visual comparison; keep execution disabled."
- "Change the comparison handoff to Codex and request a correctness verdict for each selected branch without modifying files."
