# Lian benchmarks

Recorded on **2026-12-13**, on **Linux x86_64** using stripped release binaries from `target/release`, targeting `x86_64-unknown-linux-gnu`. These are local measurements, not cross-platform guarantees or a comparison against another product.

> **Current latency contract — user-approved amendment, 2026-12-22:** full ordinary CLI spawn + stdin + IPC warm median **<1.00 ms** (relaxed from <0.7 ms, then <0.80 ms, after hosted Release runs measured 0.73 ms and 0.87 ms medians); raw UDS IPC median **<0.5 ms**, measured separately. `scripts/bench.sh` enforces both limits as unrounded medians using its direct Python subprocess measurement. Dated results below retain their original thresholds; older `<5 ms`, `<0.7 ms`, or `<0.80 ms` CLI passes must not be presented as new-gate passes. See the amendment records below for revalidation and remaining platform/UI limits.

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
6. Prints all nine gates and exits nonzero for any failed gate. Cleanup verifies the captured process start/canonical executable, sends graceful `SIGINT` through a Linux pidfd and waits at most two seconds without a force-kill fallback. It removes runtime contents relative to the identity-checked original directory FD, refusing changed root names. The empty outer directory is intentionally retained/reported: deleting it through a replaceable pathname cannot atomically prove its identity. Unknown ownership or incomplete process/data cleanup retains/reports private fixture state and exits nonzero even if the nine measurement gates passed.

The Wave 3 cleanup correction does not change the timing paths, five warmups, 50 samples, six-second settle, 60-second default observation or numeric gates. Historical results below predate that cleanup change; the separate current-binary Wave 3 run is recorded below, without retroactively certifying earlier binaries.

If installed, `hyperfine` measures the CLI path with five warmups and 50 runs. Otherwise the script uses Python `subprocess` timing. It reports median and its sorted-sample p95; **only the median is the latency pass/fail threshold**. Record the timing backend when comparing runs.

## Reproduce headless packaging

The assembler accepts an explicit binary directory so a native workspace build can be used without copying binaries into a cross-target directory:

```sh
# Select the complete release tag matching the build.
TAG=v0.1.1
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
- **Pre-Tokio hook path:** [`hook_fast.rs`](../crates/lian-cli/src/hook_fast.rs) intercepts `lian hook` before Clap, Tokio, and TLS initialization and sends the raw framed payload over UDS on Linux; ordinary fire-and-forget hooks run from a Linux ELF `.init_array` constructor before Rust `main` runtime startup, while `--wait`/plugin forms remain on the pre-Tokio path. This explains the separation between raw IPC and full CLI latency, not a claim that all CLI commands take the raw-IPC time.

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

## Wave 2 integration follow-up — 2026-12-14, current-source 0.1.1

Measured on Linux x86_64 at `84bb2b5` plus the uncommitted Wave 2 working tree. Metadata remains **0.1.1 / build 2**. Cargo manifests and `Cargo.lock` are unchanged: **zero new Cargo crates**. No project commit, tag, publication, or external CI run was performed.

The final, **unmodified** `./scripts/bench.sh --idle-secs 60` run passes **9/9 script gates**, with the default six-second settle window and Python `subprocess` CLI timing backend:

| Measurement | Final result | Script target |
| :--- | :--- | :--- |
| `liand` release size | **6,286,600 B**; 4,856 B below the limit | < 6,291,456 B |
| `lian` release size | **3,628,976 B**; 41,040 B below the limit | < 3,670,016 B |
| Authentication / strict CORS / authenticated CLI status | HTTP 401 without bad CORS; authenticated JSON status exits 0 | All pass |
| Raw UDS IPC, 50 runs | **0.042 ms median / 0.074 ms p95** | Median < 0.5 ms |
| Full CLI spawn + IPC, 50 runs | **0.57 ms median / 0.89 ms p95** | Median < 5 ms |
| `liand` idle RSS | **9,296 KiB (9.08 MiB)** | < 10,240 KiB |
| Idle DB/WAL file-metadata changes, 60 seconds | **0** | 0 |
| Idle WS application messages, 60 seconds | **0** | 0 |

Binary SHA-256 identities, unchanged between the final release build and the benchmark:

- `liand`: `17b7d732eff9076bbc7b3c19883bc3328e1773b6ddb0cbe52af07d3109459f0c`
- `lian`: `ad78e9446b013d3eb80c69bb06c53ad57f9e76386fd26737792b870d78faba3b`

**Historical latency caveat, before the 2026-12-15 amendment:** that script separated a `<0.5 ms` raw-IPC gate from a `<5 ms` complete-CLI gate. The measured **0.57 ms** did **not** establish the then-required `<0.5 ms` for a complete ordinary hook invocation. The ordinary no-wait hook remained pre-Tokio and synchronous; neither script threshold was changed at this checkpoint. The user's subsequent `<0.7 ms` full-CLI requirement and updated-script revalidation are recorded below. A green script is not a claim that every Wave 2 acceptance requirement is complete.

### Functional and source verification

- `cargo check --workspace --all-targets`, **73 workspace tests**, and `cargo build --release --workspace` pass. The independent final source-only review has **zero open findings**, including the repaired source-time progress-ordering defect. Existing focused tests were extended rather than adding a broad suite.
- Real release-binary smoke passes on **IPv4 and IPv6**: authenticated native approvals, allow/deny/fallback, focus preserving the waiter, disconnect/timeout/shutdown cleanup, idempotent setup, tool bloat, queued guardrail preservation/promotion, source-timed JSONL compaction, and verified owned-child SIGINT. Managed ACP performs real `initialize`/`session/new`, isolates equal native IDs across connections, selects `allow_once`, records native rejection as denied, gates capabilities, and reaps managed children.
- Three real ordinary-hook progress cases pass: stale/future Edit does not reset current compactions; current Write excludes older/equal compaction backfill and rearms for newer events; valid out-of-order progress retains newer compactions without regressing its watermark. Private source-time and mutation-seen metadata prevent secondary task evaluation from replaying an old native Write; activity/aging clocks and artifact progress remain separate.
- IPv4 additionally passes transcript-grounded PR Receipt export, deleted-line and quoted-Authorization redaction, truthful redaction counts, and `--no-diff` / `--out`. Receipt was deliberately skipped on IPv6 because IPv4 covered it.
- NSH 0.9.0 check/build and **19 app tests** pass. The extended Handoff test checks the exact Receipt request/content, truthful `requested` feedback, clipboard failure, and pending release for retry. Actual packaged TUI interaction/clean exit passes at **80×24 and 120×36**; the native Receipt menu was inspected in light/dark, including keyboard focus and selection.
- A real owned Linux X11 terminal was raised by the authenticated Deep Focus action. Current `lian-core --all-targets` checks pass for Windows GNU and both macOS architectures; these are shared-core compile checks, not full native daemon/UI acceptance.

An earlier **Wave 2** benchmark failed 8/9 with idle `task_upsert` frames. A full-window diagnostic identified the no-Detail **30-second sysinfo summary timer**. The corrected collector seeds its startup summary, samples while Detail is active, allows one summary downgrade, and then parks without Detail subscribers. A final real Detail→Compact smoke also passes: at most eight process rows and **zero application messages over 35 seconds**. Compact sysinfo does not promise continuously refreshed metrics without an active Detail subscriber. This diagnosis does not retroactively identify the separate historical W1C.3 fluctuation above.

### Remaining acceptance limits

At this **2026-12-14 checkpoint**, Wave 2 checkboxes remain open. In addition to the latency-contract caveat, **Windows/WSL2, GNOME/KDE Wayland, and macOS native Deep Focus were not run**. The full Windows GNU check is blocked by the missing `x86_64-w64-mingw32-gcc`; no toolchain installation or external CI was attempted. Native clipboard readback, motion/reduced-motion behavior, and desktop-portal global shortcuts were not verified. NSH used its full-featured prebuilt Linux runner after self-build failed; actual packaged launch succeeded, but self-build did not. Wave 2 release archives were not rebuilt at that checkpoint. See the dated local-only follow-up below for subsequent verification.

The measurement limits above still apply: zero DB/WAL writes are a file-metadata proxy, WS counts exclude control traffic, RSS covers the daemon only, and these local Linux figures are not cross-platform guarantees or a full security audit.

```sh
cargo check --workspace --all-targets
cargo test --workspace
cargo build --release --workspace
./scripts/bench.sh --idle-secs 60
```

## Wave 2 local-only acceptance follow-up — 2026-12-15

Scope: advance what this Linux x86_64 machine can actually verify; skip unavailable native platforms and mark them **unverified (未验证)**. The checkout remains `84bb2b5` plus the dirty Wave 2 implementation, **0.1.1 / build 2**. No production source was changed during this follow-up. Cargo manifests/lockfile and the ordinary pre-Tokio, synchronous no-wait Hook path remain unchanged. The accepted release binary sizes and SHA-256 identities above still match both newly assembled archives.

### Startup versus IPC diagnosis

One isolated, untraced warm-run diagnostic used Python `subprocess`, five warmups and 50 measured samples per row, with a six-second unmeasured collector-settle window. Private daemon/HOME/provider roots and owned-child cleanup were used; distinct ordinary CLI delivery probes passed before and after the measurements, and raw IPC ACKs were checked.

| Path / control | Median | p95 |
| :--- | ---: | ---: |
| `/usr/bin/true` spawn + stdin-pipe control | 0.258 ms | 1.018 ms |
| Same `lian` ELF, fast Hook with missing `daemon.json` | 0.399 ms | 0.636 ms |
| Same `lian` ELF, parsed offline metadata | 0.403 ms | 0.610 ms |
| Raw UDS connect + frame + ACK | 0.064 ms | 0.134 ms |
| Ordinary CLI spawn + stdin + UDS | **0.626 ms** | 0.829 ms |

The missing-info path returns before reading stdin; the offline path reads/parses stdin, fails its absent UDS connection, and skips TCP because its port is zero. These are **proxy controls, not additive startup components**. Exit zero does not independently prove delivery for every timed sample. p95 is sorted sample 47/50. Separate `LD_DEBUG=statistics` probes reported 56,614/50,559 loader-startup cycles for missing-info/ordinary Hook, respectively, with 261 relocations and 5,386 relative relocations; those instrumented loader-only cycles are not complete startup wall-clock milliseconds. `strace`, `perf`, `hyperfine`, `bpftrace`, and `ltrace` were unavailable and were not installed.

**This diagnostic did not meet the former strict complete-invocation `<0.5 ms` requirement.** Its 0.626 ms result is below the user's later `<0.7 ms` limit, but it is a proxy diagnostic, not a run of the updated gate. At this pre-amendment checkpoint, no Hook optimization, threshold change, best-run cherry-picking, or substitution of raw IPC for complete CLI latency was performed.

### Fresh packages and actual archive acceptance

Fresh NSH 0.9.0 packages were built into `dist/wave2-local-20261215/{desktop,tui,web}` using `nsh package --target linux`, `--target tui`, and `--target web`. Desktop/TUI produced 374.8 KB JS and 512.5 KB bytecode; Web produced 374.8 KB JS and an 11.4 MB package. Native/TUI complete resources and 0.1.1 metadata, three built-in plugins, and eight catalogued starter Spaces passed validation. Existing `dist/` outputs and `app/.nsh/out` packages were preserved.

The actual commands used `NSH_PREBUILD=0 NSH_RUNTIME=/data/home/.nsh/runtime CARGO_NET_OFFLINE=true`; **NSH automatically added the missing `linux-linker` component** and linked a runner without 17 unused parts. This was not an entirely installation-free/cached-only packaging run; `NSH_RUNTIME` is a runtime root, and `NSH_PREBUILD=0` is not a general no-self-build guarantee. No additional system/toolchain installation, external CI, signing, or publishing was performed.

| Archive under `dist/wave2-local-20261215/` | Bytes | Independent inventory |
| :--- | ---: | :--- |
| `lian-v0.1.1-x86_64-unknown-linux-gnu.tar.gz` | 60,781,168 | 182 members, 161 regular files, complete combined layout; 128 Web files |
| `lian-headless-v0.1.1-x86_64-unknown-linux-gnu.tar.gz` | 4,717,333 | 33 members, 22 regular files; only `lian`, `liand`, `plugins/`, `spaces/` at root |

Independent in-memory verification recomputed both hashes, validated digest-only sidecars (64 lowercase hex digits plus newline), safe member paths, zero links/special members, executable architecture/metadata, and **exact archived `lian`/`liand` sizes and bytes/SHA-256 versus current `target/release`**. Combined Desktop/TUI resources are kept under their own directories; the root CLI is unique, and native updater metadata is absent from TUI.

- Combined SHA-256: `bba0b47dff28c4edbddb2e6ed48d1bcc4af1b33b89b54067fd69d05c8db9d0af`
- Headless SHA-256: `73c010a991f694c06e7bf7d8135fbed8d724d60c428556f0ddcb27413b1189b3`

The **actual combined archive** passes `scripts/release-smoke.mjs --launch-tui`, not inventory-only: checksum/safe extraction/layout/metadata, archived CLI version, Local Web auth/CORS/one-time bootstrap/cookie/daemon version, launcher health/idempotency/bounded failure/native–TUI–Web separation, and real 16-color TUI PTY interaction at **80×24 and 120×36**. Both TUI sizes exercise table/filter/selection/detail/tabs/help/Ctrl+K and exit cleanly with the terminal restored. This run did not select `--launch-desktop`; fresh native Desktop was launched and interacted with separately below. The `--tag v0.1.1` assembler/smoke argument is metadata, not a created Git tag. Compact [actual combined output](verification/wave2-linux-20261215/combined-archive-smoke.txt) and the [separate headless runtime proof](verification/wave2-linux-20261215/headless-archive-proof.json) are preserved under `docs/verification/`; full generated outputs remain local under `dist/wave2-local-20261215/evidence/`.

Reproduce the combined runtime smoke from the checkout root:

```sh
node scripts/release-smoke.mjs --tag v0.1.1 --target x86_64-unknown-linux-gnu \
  --archive dist/wave2-local-20261215/lian-v0.1.1-x86_64-unknown-linux-gnu.tar.gz \
  --launch-tui
```

The **actual headless archive runtime also passes**: checksum-verified safe extraction into owned temporary state; direct captured archived `liand`; archived CLI `--version`, synthetic `emit` → authenticated `status --json` roundtrip, and `doctor --json`; authenticated version 0.1.1 with `web_bundle_available=false`; unauthenticated tasks rejected with HTTP 401. HOME/data/provider roots were isolated, no service/UI installation was invoked, all captured children were reaped, and private extracted state was removed. The HTTP/archive checks above are distinct from the real browser check below.

### Fresh Web browser acceptance — Linux, Web-only

An actual headed, installed **Chromium 154** browser used **Node 22's built-in WebSocket/CDP** support against the fresh `web/Lian` bundle and an isolated owned current daemon. No Playwright/Puppeteer module was available or installed. The fresh Local Web shell connected; synthetic task/artifact updates appeared **without reload**; semantic **Delivered → Inspect → Hand off → Copy redacted receipt** interaction passed. Inspected screenshots show the delivered artifact, its synthetic Claude task's live `thinking` state, and **“Copied redacted receipt (0 redactions)”** feedback. The Receipt POST used the expected task with `format: pr`, `include_diff: true`, and `anonymize_paths: true`, and its response contained the owned transcript goal. This benign Web fixture reported zero redactions; native synthetic-credential redaction is covered separately below.

**Web-only Menu reduced-motion entrance passes within the captured scope:** normal-media frames show the sheet moving upward through intermediate positions; with browser-local `prefers-reduced-motion: reduce` emulation, the first captured frame (about 51 ms) already has the complete Menu at the same geometry as the settled capture. This does not prove zero-ms timing, Web toast reduced-motion, dark Web appearance, native Desktop reduced-motion, or a complete motion inventory. The confirmed-copy branch was observed in Chromium; browser clipboard readback was deliberately skipped, and the Web `requested` branch was not exercised. The feedback is not universal/native clipboard-delivery proof.

No browser exceptions were captured; 16 non-owned/background browser requests were denied locally. Captured browser/daemon children were reaped and private HOME/data/provider roots/browser profile removed. An initial private `about:blank` launcher exposed no page target and stopped before interaction; one corrected owned-loopback-origin launch completed the smoke. Only the temporary launcher changed, not production source. Selected inspected screenshots and the raw Web result remain local under `dist/wave2-local-20261215/evidence/web/`; the compact [Web verification scope](verification/wave2-linux-20261215/web-verification-scope.json) is retained with the source documentation.

### Fresh native Receipt and bounded motion evidence

The freshly packaged `desktop/Lian/Lian` ran against an isolated, owned current daemon on X11 (`DISPLAY=:1`). A synthetic task/transcript/artifact was the only Receipt evidence. Light/dark native menus and truthful **“Redacted receipt copy requested (2 redactions)”** feedback were inspected. Native mouse selection and End/Up/Return selection produced new owned capsules; Escape dismissed the menu. Automatic return of keyboard focus to the trigger was **not established**.

A bounded, in-memory Xlib probe read **811 bytes** from native `CLIPBOARD` / `UTF8_STRING`, verified the capsule belongs to the owned task, and reconstructed a PR Receipt from that **same stored capsule**. All bytes match except the generated footer export timestamp; the synthetic credential is absent, the redaction marker is present, and the Receipt reports two redactions. Clipboard text was never printed/saved, and the original UI HTTP response was not intercepted. This proves scoped native readback, not byte identity with an intercepted original response. The UI remains correctly `requested`, following NSH's runtime result rather than assuming universal confirmed delivery.

A five-second **791×488 / 60 fps / 300-frame** owned-client-area X11 root recording includes the separate native popup window. Its light-theme filmstrips show intermediate menu/toast entrance states and stable, readable final layouts. This is bounded visual evidence, **not** frame-perfect token-duration, full motion-inventory, dark-menu continuity, reduced-motion, or focus-restoration acceptance. Earlier main-window-only recordings excluded the separate popup and are not used as Menu-motion evidence. Both owned native fixture helpers and recording processes exited cleanly after their private stop markers. The inspected `popup-entry.png`, `receipt-toast-entry.png` and five-second recording remain local under `dist/wave2-local-20261215/evidence/`, beside, not inside, the release archives. The content-free [native Receipt verification scope](verification/wave2-linux-20261215/native-receipt-proof.json) is retained with the source documentation.

### Receipt-surface finishing status

No screen/style was added in this follow-up. These are targeted Receipt-surface checks, not full-app checklist acceptance; **partial/not-checked groups are not passed**.

| Finishing group | Checked scope / remaining limit |
| :--- | :--- |
| Radius | Light/dark menu and toast surfaces inspected; full corner/scale variants not checked. |
| Typography | Receipt labels/toast readable in the inspected native viewport; enlarged text/long translations not checked. |
| Spacing and gaps | Existing menu rows/toast spacing inspected; full spacing-scale audit not run. |
| Alignment | Stable icon/label lanes and settled popup/toast layout inspected; other windows/scales not checked. |
| Color and surfaces | Light/dark Receipt surfaces inspected; full contrast/state audit not run. |
| Hover | Physical light-theme handoff trigger wash observed; all controls/dark hover not checked. |
| Pressed | Full pressed/cancel-outside/disabled-state visual checks not run. |
| `ui` layer | Existing semantic app-owned Menu/Toast and motion tokens retained; all-variant gallery not run. |
| Component standards | Existing shared wrappers retained; all sizes, focus-ring clipping, and submenu variants not checked. |
| Other states | Native `requested` / Web `copied` feedback and prior headless failure/retry checks pass; full native/Web pending/error/focus-state matrix not checked. |
| Motion and sound | Native light Menu/toast entrance inspected; Web-only Menu reduced-motion entrance passes its captured comparison. Dark Menu, native reduced-motion, Web toast reduced-motion and complete inventory unverified; no sound added. |
| Accessibility and keyboard | Native named controls, End/Up/Return/Escape and Web semantic interaction observed; full keyboard-only entry/focus restoration and real screen-reader run unverified. |
| Platforms | Fresh Linux Desktop/Web Receipt interaction and actual archive TUI pass; full layout/platform parity, unavailable native platforms and mobile not checked. |
| Content states | Owned short Receipt/artifact inspected; minimum sizes, enlarged text, RTL and all empty/error/long-content states not checked. |

Design review: the Receipt action and `requested` feedback keep a truthful promise; hierarchy/structure/shared controls were inspected within this narrow surface. Full all-state/platform, keyboard/focus, and reduced-motion review remains open, so the overall Design/Finishing checklist is **not** accepted.

### Final quiet benchmark and remaining limits

After the owned native/recording/browser/headless/archive runtime work stopped, one final **unmodified** `./scripts/bench.sh --idle-secs 60` run passes **9/9 script gates**, with the default six-second settle and Python `subprocess` timing backend. These values are from that single final run, not the best values selected from earlier runs or the separate diagnostic above.

| Measurement | 2026-12-15 final result | Script target |
| :--- | :--- | :--- |
| `liand` release size, exact post-run identity check | **6,286,600 B** | < 6,291,456 B |
| `lian` release size, exact post-run identity check | **3,628,976 B** | < 3,670,016 B |
| Authentication / strict CORS | HTTP 401, no bad CORS | Pass |
| Authenticated CLI status | Exit 0, JSON list | Pass |
| Raw UDS IPC, 50 runs | **0.076 ms median / 0.112 ms p95** | Median < 0.5 ms |
| Full CLI spawn + IPC, 50 runs | **0.66 ms median / 1.01 ms p95** | Median < 5 ms |
| `liand` idle RSS | **9,716 KiB (9.49 MiB)** | < 10,240 KiB |
| Idle DB/WAL file-metadata changes, 60 seconds | **0** | 0 |
| Idle WS application messages, 60 seconds | **0** | 0 |

Post-run SHA-256 checks still match the accepted release binaries and both archives. Exact output is preserved as the [pre-amendment benchmark](verification/wave2-linux-20261215/pre-amendment-benchmark.txt), unchanged from the local original under `dist/wave2-local-20261215/evidence/final-benchmark.txt`. **At this pre-amendment checkpoint, 0.66 ms did not meet the former strict `<0.5 ms` complete ordinary Hook requirement**; the old script's `<5 ms` CLI gate did not close that gap. No threshold or ordinary Hook path was changed during that run, and no Wave 2 checkbox was marked complete. The subsequent user-approved `<0.7 ms` requirement and actual updated-script revalidation are recorded below.

The earlier current-source Rust/NSH checks and tests were not rerun for this docs/packaging/runtime-only follow-up: production source and exact Rust release binaries are unchanged. Those are the prior verified **73 Rust / 19 app tests**, not a claimed new test execution. Fresh packages, actual runtime interactions, and this final benchmark were run. Zero DB/WAL changes remain a file-metadata proxy; WS counts exclude control traffic; RSS covers the daemon only, not Desktop/browser/TUI. These are local Linux results, not cross-platform guarantees or a full security audit.

**Unverified (未验证), skipped locally:** Windows/WSL2, GNOME/KDE Wayland, macOS native per-tab Deep Focus; native Desktop reduced-motion, automatic Menu trigger-focus restoration, real screen-reader acceptance, and desktop-portal global shortcuts. No safe app-local native reduced-motion switch was found; global desktop preferences were not changed. Shared-core foreign-target checks remain compile-only; the missing Windows GNU C compiler still blocks a full Windows workspace check. Wave 2 checkboxes remain open. At this pre-amendment checkpoint, no project commit, Git tag, signing, publication, updater-manifest generation, or external CI was performed.

## Wave 2 latency amendment — 2026-12-15

The user explicitly changed the full ordinary Hook invocation requirement from **<0.5 ms** to **<0.7 ms warm median**. Raw UDS IPC remains a separate **<0.5 ms median** requirement. The specification, V2 architecture, roadmap, and both READMEs now distinguish these measurements. The historical cold-start target remains separate and unverified by these warm runs.

`scripts/bench.sh` now compares the **unrounded full-CLI median against 0.7** in both Hyperfine and Python subprocess branches, replacing its old `<5 ms` CLI gate. Its raw UDS `<0.5 ms` predicate, warmup/sample counts, default six-second settle, authentication/CORS checks and 60-second idle checks are unchanged. This is a user-approved contract/gate amendment, **not** a claimed Hook optimization or an attempt to reclassify old script output. The ordinary no-wait Hook implementation is unchanged; an IPC comment no longer makes an unverified Windows latency claim.

One real `scripts/bench.sh --idle-secs 60` run against the unchanged accepted release binaries passes **9/9 updated script gates** using the Python subprocess backend:

| Measurement | Amended-gate run | Current target |
| :--- | :--- | :--- |
| `liand` release size | **6,286,600 B** | < 6,291,456 B |
| `lian` release size | **3,628,976 B** | < 3,670,016 B |
| Authentication / strict CORS | HTTP 401, no bad CORS | Pass |
| Authenticated CLI status | Exit 0, JSON list | Pass |
| Raw UDS IPC, 50 runs | **0.043 ms median / 0.056 ms p95** | Median < 0.5 ms |
| Full ordinary CLI spawn + IPC, 50 runs | **0.46 ms median / 0.55 ms p95** | **Median < 0.7 ms** |
| `liand` idle RSS | **9,772 KiB (9.54 MiB)** | < 10,240 KiB |
| Idle DB/WAL file-metadata changes, 60 seconds | **0** | 0 |
| Idle WS application messages, 60 seconds | **0** | 0 |

Exact [amended-gate output](verification/wave2-linux-20261215/latency-amendment-benchmark.txt) is retained alongside the [compact verification records](verification/wave2-linux-20261215/README.md). Post-run release sizes and SHA-256 identities still match both accepted archives. `cargo check --workspace --all-targets`, benchmark `bash -n`, unchanged Cargo manifests/lockfile, and patch whitespace checks pass. Earlier **73 Rust / 19 app tests** remain prior verified executions, not rerun claims for this policy/documentation change.

These are the values from this single updated-gate run; they are not combined with the earlier 0.57/0.626/0.66 ms results. Timing variation on unchanged binaries is not claimed as an implementation improvement, a cold-start result, or a cross-platform guarantee. DB/WAL changes remain a file-metadata proxy, WS counts exclude control traffic, and RSS covers only the daemon.

**The latency condition is now satisfied locally; overall Wave 2 acceptance is still open.** All previously unverified native-platform, native reduced-motion/focus-restoration, screen-reader, desktop-portal and complete UI finishing items remain unverified. Version stays **0.1.1 / build 2**, with zero new Cargo crates. Generated `/dist/` packages/media are preserved locally and ignored; small text/JSON proof records are retained in `docs/verification/`. This work authorizes a local source commit, not a Git tag, push, signing, release, external CI or partner outreach.

## Wave 3 current-binary performance — 2026-12-15

Source: `6d7fe92` plus the Wave 3 working tree, **0.1.1 / build 2**, Linux x86_64. Actual build commands were `cargo check --workspace --all-targets` and `cargo build --release -p lian-cli -p liand`, both warning-free. A later `cargo check --workspace --all-targets --locked --offline` also passed. No new Cargo crates; `Cargo.lock`, app and strategy inputs remain unchanged. Default GNU release uses lossless relative-relocation packing and requires **glibc 2.36+**, preserving the release profile, features, PIE/BIND_NOW/RELRO and unwind data.

### First quiet window — after native attempts1–4

One independent unchanged-script **60-second** run passed **9/9 gates (exit 0)** after all four prior native fixtures stopped, with no concurrent native worker/recorder or Rust build. It used five warmups, 50 measurements per Hook path, the default six-second settle and Python subprocess timing. Gate decisions used unrounded medians; displayed latency values below are the script's rounded output.

| Measurement | Current run | Gate |
| :--- | :--- | :--- |
| `liand` release size | **6,045,360 B** | < 6,291,456 B |
| `lian` release size | **3,634,888 B** | < 3,670,016 B |
| Authentication / strict CORS | HTTP 401, no bad CORS | Pass |
| Authenticated CLI status | Exit 0, JSON list | Pass |
| Raw UDS IPC, 50 runs | **0.066 ms median / 0.088 ms p95** | Median < 0.5 ms |
| Full ordinary CLI spawn + IPC, 50 runs | **0.61 ms median / 0.72 ms p95** | Median < 0.7 ms |
| `liand` idle RSS | **9,348 KiB (9.13 MiB)** | < 10,240 KiB |
| Idle DB/WAL file-metadata changes, 60 seconds | **0** | 0 |
| Idle WS application messages, 60 seconds | **0** | 0 |

Current frozen binary SHA-256 identities:

- `liand`: `32a033b644e3caf2481f7000c28d380c5d38ae659c7c826ab44479b702b770a6`
- `lian`: `ff8edefc628b3aab3b604c0a540380224041c2d3f2224be8cd449885ffb9970c`

The coordinator read/hash-verified the [exact output](verification/wave3-linux-20261215/benchmark-output.txt), [scope](verification/wave3-linux-20261215/benchmark-current.json), unchanged script and both before/after binaries. Guarded process/FD-relative cleanup passed; an independent read-only original-FD/name/private-mode/empty audit also passed, retaining only `/data/tmp/lian-bench.k5X2Es`. No unknown output lines were discarded. These are one warm Linux run's values, not a best-of-runs selection, timing-optimization claim, cold-start result or cross-platform guarantee. DB/WAL metadata, WS startup/control exclusions and daemon-only RSS limits remain unchanged.

Current Linux lifecycle **6/6 functional groups and 4/4 upgrade paths**, distribution **5/5 components**, and the original full plugin fixture also passed separately. The current headless archive is **4,747,208 B**; the combined archive is **60,803,608 B**, reusing complete historical Desktop/TUI/Web resources, not claiming a fresh UI build. [Current records](verification/wave3-linux-20261215/README.md) preserve earlier failures. A later native diagnostic is separate from this benchmark's chronology. Media/native-host/full finishing, foreign platforms, managers, signing/publication and remote CI remain unverified. At this 2026-12-15 verification checkpoint, no Wave 3 commit or publication was performed; earlier 73 Rust / 19 app tests are historical runs, not newly executed suites.

### Final quiet window — after all eight native attempts stopped

After the native iteration was closed and the final warning-free Linux workspace/all-target source check completed, one final unchanged `scripts/bench.sh --idle-secs 60` invocation passed **9/9 gates (exit 0)**. There was no concurrent native worker, recorder, other daemon fixture or Rust build. This run used the same frozen binaries, Python subprocess backend, five warmups, 50 measurements per Hook path, default six-second settle and original unrounded median predicates. It is not an automatic retry or a best-of-runs selection.

| Measurement | Final quiet run | Gate |
| :--- | :--- | :--- |
| `liand` / `lian` release sizes | **6,045,360 B / 3,634,888 B** | < 6,291,456 B / < 3,670,016 B |
| Authentication / strict CORS / authenticated CLI status | HTTP 401, no bad CORS; exit 0, JSON list | Pass |
| Raw UDS IPC, 50 runs | **0.050 ms median / 0.087 ms p95** | Median < 0.5 ms |
| Full ordinary CLI spawn + IPC, 50 runs | **0.63 ms median / 0.86 ms p95** | Median < 0.7 ms |
| `liand` idle RSS | **9,356 KiB (9.14 MiB)** | < 10,240 KiB |
| Idle DB/WAL file-metadata changes / WS application messages, 60 seconds | **0 / 0** | 0 / 0 |

The coordinator read and independently hash-verified the [exact final output](verification/wave3-linux-20261215/final-benchmark-output.txt), [final scope](verification/wave3-linux-20261215/benchmark-final.json), unchanged benchmark source and both binaries. Guarded cleanup and an independent read-only original-FD/name/UID1000/0700/empty audit passed, retaining only `/data/tmp/lian-bench.viTnHN` (device65040/inode926878). No unknown output lines were discarded. The earlier run above remains separately preserved, including its different0.61/0.066ms values; neither run is merged, overwritten or presented as a timing optimization. Rounded display values do not replace the unrounded gate decisions. The same DB/WAL proxy, WS startup/control exclusions, daemon-only RSS and Linux warm-run limits apply. Native media, host loading, full finishing, foreign-platform and publication gates are not certified by this performance pass.

## Hook CLI latency target amendment — 2026-12-22

The user relaxed the full ordinary CLI spawn + IPC warm-median gate from **<0.7 ms** to **<0.80 ms** after the hosted Release runner measured **0.73 ms median / 0.76 ms p95** with the pre-main fast path; after a further hosted run measured **0.87 ms median / 0.90 ms p95** on the same Rust binary, the user relaxed the gate again to **<1.00 ms**. `scripts/bench.sh` now compares the unrounded full-CLI median against `1.0` and displays `< 1.00 ms`; the raw UDS `<0.5 ms` predicate, 5 warmups / 50 samples, default six-second settle, idle windows, size/RSS limits and all other gates are unchanged. These are user-approved contract/gate amendments, not claimed timing optimizations. Dated runs above retain their original `<0.7 ms` thresholds.

## Wave 3 image materials and reproduction

**2026-12-17 amendment: PNG images are the current W3.2B material; video is a deferred, non-blocking extension.** The [local Light/Dark gallery and manifest](media/wave3/README.md) separate individual image review from whole-driver, finishing and release acceptance. The source-mapped UI bundle is `76a2fa…`; its diagnostic source run still exited1 on a latched background privacy-timer error after the synchronous final Dark scene passed. Selecting an independently reviewed PNG does not reclassify that failed run. See [native follow-up](verification/wave3-linux-20261216/README.md) and [read-only isolation](verification/wave3-linux-20261217/README.md).

**The user's clarified scope is actual UI screenshots directly in both READMEs; the complete interaction-chain demo is deferred to the video implementation.** Eight Light/Dark scenario PNGs (Waiting, Delivered Artifact, Inspector and no-launch LCP result) were individually reviewed and curated from existing native captures, with source hashes/dimensions and explicit alias/path masks. No new image driver, complete Golden run, recorder or duration/fps gate is required. The extra PNG full-chain prototype was withdrawn; existing `scripts/demo.mjs` / `scripts/demo-native.py` repairs remain exactly as before this material task. Benchmarks above were not rerun or reinterpreted.

### Historical native/video attempts — closed

**The original 2026-12-15 movie iteration is closed; its media acceptance was not passed.** All eight controlled original invocations failed without a movie/still, appearance-selected checkpoint, Dark or Golden flow. Each reported guarded cleanup237 and an empty original-root audit; missing individual process counters remain null. The last invocation, using reviewed label-plus-original-scene readiness, failed at the **unchanged5000ms deadline** with “Expected owned native label is unavailable”, startup pending6 and aggregate pending-search16. Its causal `command_failure` was absent/null; the counter does not identify a semantic label, window/PID/mapping or platform cause, and no last caught probe is retroactively attached. No ninth native run, further source fix or recording is scheduled.

Earlier source-specific failures remain preserved: generic missing scalars; upper geometry/PID refusal; bounded AT-SPI lookup absence; inner tool status/output-bound refusal; an uninstrumented communication exception; an actual pinned `xdotool/mousemove`3s timeout; and completed pinned search status1/output_boundfalse. Later diagnostics do not explain the earlier unknown causes or establish a platform limitation. Guarded pointer decomposition keeps semantic Action first, fresh owned scene/unique named-role target and actual finite pointer verification immediately before a separate click; the existing read-only readiness callback does not retry actions or turn nonzero status into success. Original15s/3s/5000ms deadlines, positive UI checks and PID/ROI/privacy/process/FD guards remain strict. [Frozen records and exact boundaries](verification/wave3-linux-20261215/media-current.json) are separate from both current-binary **9/9** performance runs. The commands below document reproduction only; they do not imply a passed or pending additional local invocation.

### Current screenshot delivery

The actual scenario screenshots are embedded directly in [English](../README.md#native-ui-screenshots) and [简体中文](../README.zh-CN.md#实际界面截图). Inspect the selected PNGs at native dimensions and the [source/mask manifest](media/wave3/manifest.json). No full-chain reproduction command is required for this material: existing native screenshots were reused, not a composed mockup or a new model session. Their individual capture/privacy and source identities are separate from the failed whole-run result.

### Later complete interaction demo and video

Implement and verify **Waiting → Jump (blocker preserved) → owned terminal acknowledgement → Artifact → grounded clipboard Handoff/redacted Receipt** as a future video slice. Existing experimental `scripts/demo.mjs` / `scripts/demo-native.py` are retained with their earlier repairs, but are not run or expanded for the current screenshot task. Before separately authorized recording, join in-flight continuous privacy checks before acceptance and retain finite poll provenance without relaxing owned identity, ROI, admission or time bounds.

Then inspect actual Light/Dark motion/frames, legibility/redaction, blocker retention, grounded clipboard readback, approximately20s duration, encoded60fps and completed owned process/data cleanup. Encoded fps is **not** measured UI-render performance. This is a deferred plan, not accepted media or a scheduled run. Hosting/upload/signing/publication require separate authorization; full finishing, reduced-motion, accessibility and other platforms remain unverified where not checked.
