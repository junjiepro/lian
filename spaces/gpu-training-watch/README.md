# GPU Training Watch

Watches CLI training tasks, host sysinfo, and Claude Code. Reads GPU name,
utilization, used/total memory, and temperature every 5 s through `nvidia-smi`.
Surfaces `metric_snapshot` artifacts on `succeeded` and `waiting_input` in a bento
layout. Live telemetry remains visible; snapshot updates do not trigger
notifications. Training results must come from observed tasks, not GPU readings.

**Action:** `Jump to training terminal` focuses the selected task's recorded
window when available.

**Permissions:** Observe `cli`, `sysinfo`, and `claude-code`; decision and
guardrail notifications. No Git reads or network hosts. Execution requires
approval of the exact `nvidia-smi` query in `space.toml`. Requires an NVIDIA GPU,
a compatible driver, and `nvidia-smi` on PATH on Linux or Windows.

## AI Remix examples

- "Increase the GPU sampling interval to 15000 ms and restrict training tasks to the training tag; keep the exact command grant."
- "Remove the NVIDIA CLI source and its execution grant; show metric snapshots from existing CLI training tasks and host sysinfo only."
