# Daily Research Brief

Watches Claude Code, Codex, OpenCode, and Gemini research tasks. Surfaces
`report_md` artifacts on `succeeded` and `waiting_input` in an artifact gallery,
with blocking questions available for triage. It collects reports produced by
existing sessions; it does not schedule research or browse the web.

**Action:** `Review brief with Codex` hands the report to installed local Codex
for a citation and assumptions review using the supplied context only.

**Permissions:** Read-only observation of `claude-code`, `codex`, `opencode`, and
`gemini`; notifications for artifacts, decisions, and guardrails. Git reads are
disabled. No network hosts or execution grants (`exec = []`).

## AI Remix examples

- "Collect only reports from tasks tagged topic:compiler and retain read-only permissions."
- "Switch to a decision desk for unresolved research questions and hand off report reviews to OpenCode; do not add network hosts or commands."
