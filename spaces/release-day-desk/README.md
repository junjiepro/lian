# Release Day Desk

Watches Claude Code, Codex, and CLI release tasks. Reads Git status every 15 s and
tags every 60 s in `${space.repo_path}`; bind the repository path before use.
Surfaces `pull_request` and `metric_snapshot` artifacts on `succeeded` and
`waiting_input` in a decision desk. Pull request links and check results must
come from observed task output; a Git status result is not release verification.

**Action:** `Verify release checklist` hands context to installed local Claude
Code. The prompt reports missing evidence without publishing or changing refs.

**Permissions:** Observe `claude-code`, `codex`, and `cli`; Git reads; artifact,
decision, and guardrail notifications; network host `api.github.com` only.
Execution requires explicit approval of `git status -sb` and
`git tag --sort=-v:refname -l`. No release or push command is granted.

## AI Remix examples

- "Restrict release tasks to repo:lian and add report artifacts for the checklist verdict; keep the current execution grants."
- "Remove Git polling and the GitHub network grant; use only existing agent and CLI release evidence with no execution grants."
