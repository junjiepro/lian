# Dev Ports Guard

Watches CLI services, Docker observations, and sysinfo. Reads local TCP listeners
with `ss -tlnp` every 10 s. Surfaces `preview_url` artifacts on `succeeded` and
`waiting_input` in a decision desk; notifications cover new endpoint artifacts,
blocking decisions, and guardrails. Container evidence comes from an existing
Docker source. A listening TCP port is not proof of an HTTP endpoint; preview
URLs require an address in task output.

**Action:** `Jump to service terminal` focuses the selected task's recorded
window when available. No process or container stop action is included.

**Permissions:** Observe `cli`, `docker`, and `sysinfo`; notifications. No Git
reads or network hosts. Execution requires approval of `ss -tlnp` and Linux
`ss` from iproute2. Process details depend on local OS permissions; no elevation
is requested. On Windows, remove this CLI source and grant and supply listener
data through an existing CLI source.

## AI Remix examples

- "Restrict service selectors to tasks tagged dev and notify on preview artifacts and blocking decisions only."
- "Make a Windows variant using existing CLI listener observations; remove the ss source and execution grant, and retain Docker observations."
