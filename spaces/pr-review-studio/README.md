# PR Review Studio

Watches Claude Code, Codex, Orca, and the built-in Git observer. Surfaces
`diff_summary` artifacts on `succeeded` and `waiting_input` in an artifact gallery.
Running tasks stay collapsed until an artifact or decision arrives.

**Action:** `Review with Codex` sends selected context through LCP to an installed
local Codex agent. The prompt requests a review without repository changes.

**Permissions:** Read-only observation of `claude-code`, `codex`, `orca`, and `git`;
Git reads; notifications for artifacts, decisions, and guardrails. No network
hosts or execution grants (`exec = []`). Git evidence comes from the observer,
not a Space-spawned command.

## AI Remix examples

- "Limit the selectors to tasks tagged repo:lian and retain read-only permissions."
- "Add screenshot artifacts alongside diff summaries and keep the Codex review action; do not add commands or network hosts."
