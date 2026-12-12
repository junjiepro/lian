# Multi-Repo Git

Watches Git, Claude Code, Codex, and Orca observations across configured
repositories. Surfaces `diff_summary` artifacts on `succeeded` and `waiting_input`
in a bento layout. Git selectors cover existing repository sources; a separate
status command reads `${space.repo_path}` every 15 s. Bind that path to a
repository before use. The package does not discover or modify repositories.

**Action:** `Jump to repository terminal` focuses the selected task's recorded
window when available.

**Permissions:** Observe `git`, `claude-code`, `codex`, and `orca`; Git reads;
artifact, decision, and guardrail notifications. No network hosts. Execution
requires approval of `git status -sb`. No checkout, commit, push, or branch
mutation command is granted.

## AI Remix examples

- "Add separate selectors for tasks tagged repo:frontend and repo:api; keep the existing command allowlist."
- "Remove the status CLI source and its execution grant; use only Git and agent observations from configured repositories."
