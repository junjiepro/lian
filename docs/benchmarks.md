# Lian benchmarks

Recorded on **2026-12-13**, on **Linux x86_64** using stripped release binaries from `target/release`, targeting `x86_64-unknown-linux-gnu`. These are local measurements, not cross-platform guarantees or a comparison against another product.

## Recorded measurements

[`scripts/bench.sh`](../scripts/bench.sh) evaluates nine gates. Headless archive size is a separate packaging measurement from `assemble-headless`.

| Gate | Measurement | Target | Result |
| :--- | :--- | :--- | :--- |
| 1. `liand` binary, uncompressed | **5.80 MB** (6,085,032 bytes) | < 6.00 MB | **Met** |
| 2. `lian` binary, uncompressed | **3.34 MB** (3,505,928 bytes) | < 3.50 MB | **Met** |
| 3. Localhost authentication + CORS | Unauthenticated `/v1/tasks`: **HTTP 401**, no wildcard CORS header or attacker-origin allowance | 401; no wildcard/attacker CORS | **Met** |
| 4. Authenticated CLI status | **Exit 0**, JSON task list | Exit 0, valid JSON list | **Met** |
| 5. Hook raw UDS IPC, 50 runs | **0.058 ms median / 0.127 ms p95** | Median < 0.50 ms | **Met** |
| 6. Hook full CLI spawn + UDS IPC, 50 runs | **0.72 ms median / 0.89 ms p95** | Median < 5.00 ms | **Met** |
| 7. `liand` idle RSS | **8.55 MB (8,756 KB)** | < 10 MB (10,240 KB) | **Met** |
| 8. Idle SQLite writes, 15 seconds | **0** observed DB/WAL file metadata changes | 0 | **Met** |
| 9. Idle WebSocket frames, 15 seconds | **0** application messages after startup snapshots | 0 | **Met** |
| Packaging: Headless Server archive | **4.4 MB** (4,576,543 bytes) for `lian-headless-*-x86_64-unknown-linux-gnu.tar.gz` | < 9 MB | **Met** |

**All nine script gates pass (`RESULT: PASS (9/9 gates passed)`, exit 0).** Both binaries contain the full V2 feature set (Spaces, Explore, local AI Remix, LCP, OTLP, Guardrails, and Native Service Manager) while meeting the Phase 0 microkernel size budgets without removing features:

- Unified Ed25519 signing/verification, SHA-256 hashing, and CSPRNG on `ring` (already linked by `rustls`), removing duplicate `ed25519-dalek`, `curve25519-dalek`, `sha2`, and `rand` crates.
- Replaced `axum::Json` with a lightweight `serde_json` extractor/responder in `liand`, eliminating `serde_path_to_error` monomorphization overhead.
- Replaced `tokio-tungstenite` + `futures-util` in `lian` with a minimal RFC 6455 loopback client for `lian watch`, and parsed watch frames via `serde_json::Value` instead of pulling full typed `WsServerFrame` deserializers into the CLI.
- Trimmed unused `tracing-subscriber` (`env-filter` / regex, `ansi`, `tracing-log`), `tracing` (`attributes`), `tower-http`, and `clap` (`color`, `suggestions`) features.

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

The archive contains **`liand` + `lian` + `plugins/` + all eight starter `spaces/`** and the catalog. It excludes Desktop, TUI, and Web UI bundles. The assembler writes a `.sha256` sidecar. Do not compare the **4.4 MB compressed headless archive** with a combined UI archive or with either uncompressed executable.

## Why idle writes and frames stay at zero

- **Event-driven collection:** hooks and filesystem notifications push changes. Passive adapters retain bounded fallback checks where notifications are unavailable; Lian does not claim that every collector has no timer.
- **Semantic hashing:** [`state.rs`](../crates/liand/src/state.rs) hashes stable task fields. Replayed hooks and timestamp-only changes refresh in-memory metadata without marking tasks dirty or broadcasting a task update.
- **Asynchronous SQLite batching:** [`main.rs`](../crates/liand/src/main.rs) runs a dedicated writer off Tokio workers. It sleeps on a condition variable while clean, coalesces dirty bursts for five seconds, and flushes pending changes on graceful shutdown. There is no periodic empty database transaction.
- **Adaptive `sysinfo`:** [`collectors/mod.rs`](../crates/liand/src/collectors/mod.rs) sleeps the system collector when no detail-tier subscriber exists. A detail subscription wakes it; active sampling also filters small telemetry changes. Compact-tier idle results are not a promise of zero frames while viewing live detail metrics.
- **Pre-Tokio hook path:** [`hook_fast.rs`](../crates/lian-cli/src/hook_fast.rs) intercepts `lian hook` before Clap, Tokio, and TLS initialization and sends the raw framed payload over UDS on Linux. This explains the separation between raw IPC and full CLI latency, not a claim that all CLI commands take the raw-IPC time.

## Measurement limits

- KB/MB retain the script's labels: RSS uses KiB and binary sizes divide bytes by `1024²` (MiB). Exact byte counts are recorded alongside rounded MB labels.
- “Zero SQLite writes” is the script's **file-metadata proxy**: unchanged modification time and size for `lian.db` and `lian.db-wal`. It is not SQL-statement tracing or a disk-I/O counter.
- “Zero WebSocket frames” counts **application messages** after the initial snapshots. Ping/pong control traffic is handled separately and is not counted.
- RSS covers `liand`, not Desktop, browser, TUI, mobile, agent processes, or a Cloud Web container.
- Repeated runs vary with host load, allocator state, and timing backend. The table retains a single verified run's figures; do not combine best values from different runs into a new result.
- These UDS timings are Linux-specific. Windows transport, macOS focus adapters, cloud sync, and AI Remix completion time were not benchmarked by this run.
- The localhost gate verifies one unauthenticated API path and CORS handling; it is not a complete security audit. Space `exec` approval is an application-level argv allowlist, not an OS container sandbox.

## W1C.3 follow-up — 2026-12-14, current-source 0.1.1

Release metadata remains **0.1.1 / build 2**. No tag or publication was performed. Rust workspace all-target checks, **59 tests**, and release build pass; NSH 0.9.0 check/build and **19 app tests** pass.

The last unmodified `./scripts/bench.sh --idle-secs 60` run passes **9/9 gates**:

| Measurement | Result |
| :--- | :--- |
| `liand` / `lian` release sizes | 6,128,104 B (5.844 MiB) / 3,585,160 B (3.419 MiB) |
| Raw UDS IPC, 50 runs | 0.034 ms median / 0.039 ms p95 |
| CLI spawn + IPC, 50 runs | 0.72 ms median / 1.23 ms p95 |
| `liand` idle RSS | 9,096 KiB (8.88 MiB) |
| Idle DB/WAL metadata changes / WS application messages, 60 seconds | 0 / 0 |
| Authentication, CORS, authenticated CLI status | All pass |

Current-source Desktop/TUI/Web packages were rebuilt rather than renaming old packages. The combined archive contains the exact release binaries, complete Desktop/TUI resource trees, 128 Web files, built-in plugins, and all eight starter Spaces. The headless archive contains only the two binaries, plugins, and required Spaces.

- Combined: `dist/w1c3-v011/lian-v0.1.1-x86_64-unknown-linux-gnu.tar.gz`, **60,663,841 B**, SHA-256 `8774f8bb9ed3f38d7248f1030e1d38d1098dcbef8385549103ea12a6a78e8092`.
- Headless: `dist/w1c3-v011/lian-headless-v0.1.1-x86_64-unknown-linux-gnu.tar.gz`, **4,608,266 B**; checksum and four-item root inventory verified.
- The actual combined archive passes `scripts/release-smoke.mjs`: safe extraction, architecture/metadata/inventory, real CLI/daemon/Local Web bootstrap, native Desktop connection through the selected prefixed endpoint without `nsh` on PATH, and TUI PTY interaction/clean exit at 80×24 and 120×36 with 16 colors.
- Seven additional real-daemon security groups pass, covering unauthenticated root/API/CORS, bearer-only bootstrap issuance, single-use exchange, DNS-rebound Host rejection, cookie credential-transfer/CSRF guards, and exact Origin/Host requirements for cookie-authenticated WebSockets. Archive traversal/escaping-link/checksum, metadata mismatch, and missing-Space-catalog negative checks also pass. These targeted checks are not a full security audit.

```sh
xvfb-run -a node scripts/release-smoke.mjs \
  --tag v0.1.1 --target x86_64-unknown-linux-gnu \
  --archive dist/w1c3-v011/lian-v0.1.1-x86_64-unknown-linux-gnu.tar.gz \
  --launch-desktop --launch-tui
```

**Limits:** NSH could not self-build the Linux runner and used its full-featured prebuilt runner; the packaged app was actually launched successfully. Windows GNU `lian-core --all-targets` check passes, but full Windows native runtime and remote CI were not executed locally. The new CI/release gates validate actual archives on matching hosts and explicitly inventory-check foreign architectures. An earlier idle run emitted two `task_upsert` messages; subsequent diagnostic and original-script runs did not reproduce them, so their cause remains unconfirmed.
