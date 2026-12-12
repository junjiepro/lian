# Lian benchmarks

Recorded on **2026-12-12**, on **Linux x86_64** using stripped release binaries from `target/release`, targeting `x86_64-unknown-linux-gnu`. These are local measurements, not cross-platform guarantees or a comparison against another product.

## Recorded measurements

[`scripts/bench.sh`](../scripts/bench.sh) evaluates nine gates. Headless archive size is a separate packaging measurement from `assemble-headless`.

| Gate | Measurement | Target | Result |
| :--- | :--- | :--- | :--- |
| 1. `liand` binary, uncompressed | **6.09 MB** | Phase 0 microkernel < 6.00 MB | **Not met** |
| 2. `lian` binary, uncompressed | **3.78 MB** | Phase 0 microkernel < 3.50 MB | **Not met** |
| 3. Localhost authentication + CORS | Unauthenticated `/v1/tasks`: **HTTP 401**, no wildcard CORS header or attacker-origin allowance | 401; no wildcard/attacker CORS | Met |
| 4. Authenticated CLI status | **Exit 0**, JSON task list | Exit 0, valid JSON list | Met |
| 5. Hook raw UDS IPC, 50 runs | **0.049 ms median / 0.055 ms p95** | Median < 0.50 ms | Met |
| 6. Hook full CLI spawn + UDS IPC, 50 runs | **0.63 ms median / 0.77 ms p95** | Median < 5.00 ms | Met |
| 7. `liand` idle RSS | **8.85 MB (9,060 KB)** | < 10 MB (10,240 KB) | Met |
| 8. Idle SQLite writes, 15 seconds | **0** observed DB/WAL file metadata changes | 0 | Met |
| 9. Idle WebSocket frames, 15 seconds | **0** application messages after startup snapshots | 0 | Met |
| Packaging: Headless Server archive | **4.8 MB** for `lian-headless-*-x86_64-unknown-linux-gnu.tar.gz` | < 9 MB | Met |

**Seven of nine script gates pass.** The two binary-size gates fail, so the script exits **1**, not 0. The compressed archive meeting its limit does not cancel the uncompressed binary-size misses.

The Phase 0 limits describe the original microkernel budget. The measured binaries contain the full V2 feature set: Spaces, Explore, local AI Remix, LCP, OTLP, Guardrails, and Native Service Manager, added across Phase 2–4. Feature growth is context for the misses, not a revised target or evidence that the original gates pass.

## Reproduce the script gates

From a source checkout, with Rust, Bash, Python 3, and curl installed:

```sh
cargo build --release --workspace && ./scripts/bench.sh
```

The script defaults to a **60-second** idle window. To reproduce the recorded **15-second** observation setting:

```sh
cargo build --release --workspace && ./scripts/bench.sh --idle-secs 15
```

`LIAND_BIN` and `LIAN_BIN` can select other binaries; defaults are `target/release/liand` and `target/release/lian`. Record those paths and the source revision when comparing builds. Do not substitute debug builds or remove features to improve a full-build result.

The script:

1. Creates a temporary `LIAN_DATA_DIR` and temporary `HOME`, binds a fresh daemon to loopback on an ephemeral port, and waits for `/v1/health`.
2. Checks `/v1/tasks` without authentication and with an attacker `Origin`, then checks an authenticated `lian status --json` request.
3. Sends a synthetic Claude Code hook through two paths. Each path has five warmups and 50 timed runs. Raw IPC includes connect, framed request, and acknowledgement; the CLI path also includes process startup and stdin handling.
4. Removes the synthetic task so TTL expiry cannot affect the idle window, then waits the default six seconds for startup work and the five-second writer batch to settle.
5. Reads RSS from `/proc/<pid>/status`, subscribes to the compact WebSocket tier, drains startup snapshots, and observes database/WAL metadata and subsequent WebSocket application messages.
6. Prints all nine gates, exits nonzero for any failed gate, stops the temporary daemon, and removes its data directory.

If installed, `hyperfine` measures the CLI path with five warmups and 50 runs. Otherwise the script uses Python `subprocess` timing. It reports median and its sorted-sample p95; **only the median is the latency pass/fail threshold**. Record the timing backend when comparing runs.

## Reproduce headless packaging

The assembler accepts an explicit binary directory so a native workspace build can be used without copying binaries into a cross-target directory:

```sh
# Select the complete release tag matching the build.
TAG=v0.1.0
node scripts/assemble-release.mjs assemble-headless \
  --tag "$TAG" \
  --target x86_64-unknown-linux-gnu \
  --bin-dir target/release \
  --out dist/headless
ls -lh "dist/headless/lian-headless-${TAG}-x86_64-unknown-linux-gnu.tar.gz"
tar -tzf "dist/headless/lian-headless-${TAG}-x86_64-unknown-linux-gnu.tar.gz"
```

The archive contains **`liand` + `lian` + `plugins/` + all eight starter `spaces/`** and the catalog. It excludes Desktop, TUI, and Web UI bundles. The assembler writes a `.sha256` sidecar. Do not compare the **4.8 MB compressed headless archive** with a combined UI archive or with either uncompressed executable.

## Why idle writes and frames stay at zero

- **Event-driven collection:** hooks and filesystem notifications push changes. Passive adapters retain bounded fallback checks where notifications are unavailable; Lian does not claim that every collector has no timer.
- **Semantic hashing:** [`state.rs`](../crates/liand/src/state.rs) hashes stable task fields. Replayed hooks and timestamp-only changes refresh in-memory metadata without marking tasks dirty or broadcasting a task update.
- **Asynchronous SQLite batching:** [`main.rs`](../crates/liand/src/main.rs) runs a dedicated writer off Tokio workers. It sleeps on a condition variable while clean, coalesces dirty bursts for five seconds, and flushes pending changes on graceful shutdown. There is no periodic empty database transaction.
- **Adaptive `sysinfo`:** [`collectors/mod.rs`](../crates/liand/src/collectors/mod.rs) sleeps the system collector when no detail-tier subscriber exists. A detail subscription wakes it; active sampling also filters small telemetry changes. Compact-tier idle results are not a promise of zero frames while viewing live detail metrics.
- **Pre-Tokio hook path:** [`hook_fast.rs`](../crates/lian-cli/src/hook_fast.rs) intercepts `lian hook` before Clap, Tokio, and TLS initialization and sends the raw framed payload over UDS on Linux. This explains the separation between raw IPC and full CLI latency, not a claim that all CLI commands take the raw-IPC time.

## Measurement limits

- KB/MB retain the script's labels: RSS uses KiB and binary sizes divide bytes by `1024²` (MiB). The archive figure is rounded; preserve the archive and exact byte count for future comparisons.
- “Zero SQLite writes” is the script's **file-metadata proxy**: unchanged modification time and size for `lian.db` and `lian.db-wal`. It is not SQL-statement tracing or a disk-I/O counter.
- “Zero WebSocket frames” counts **application messages** after the initial snapshots. Ping/pong control traffic is handled separately and is not counted.
- RSS covers `liand`, not Desktop, browser, TUI, mobile, agent processes, or a Cloud Web container. No CPU model, kernel revision, or Rust toolchain version was captured with the supplied baseline; none is inferred here.
- Repeated runs vary with host load, allocator state, and timing backend. The table retains the supplied run's figures; do not combine best values from different runs into a new result. A verification rerun confirmed the authenticated CLI gate and the same seven-pass/two-size-miss outcome.
- These UDS timings are Linux-specific. Windows transport, macOS focus adapters, cloud sync, and AI Remix completion time were not benchmarked by this run.
- The localhost gate verifies one unauthenticated API path and CORS handling; it is not a complete security audit. Space `exec` approval is an application-level argv allowlist, not an OS container sandbox.
