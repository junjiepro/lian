# Agent Decision Inbox

Watches Claude Code, Codex, Orca, and OpenCode. Uses `decisions_only` attention in
a decision desk: blocking decisions and final deliverables surface while running
telemetry stays collapsed. Extracts `report_md` artifacts on `succeeded` and
`waiting_input` for final reports and decision evidence. Guardrail alerts remain
eligible for notification.

**Action:** `Jump to waiting agent` focuses the selected task's recorded window
when available. The package does not approve decisions or execute commands.

**Permissions:** Read-only observation of `claude-code`, `codex`, `orca`, and
`opencode`; artifact, decision, and guardrail notifications. Git reads are
disabled. No network hosts or execution grants (`exec = []`).

## AI Remix examples

- "Limit the inbox to tasks tagged repo:lian and keep only blocking decisions and final reports visible; retain read-only permissions."
- "Add Gemini to the selector and observation grant, keep the decision-desk layout, and leave execution and network access disabled."
