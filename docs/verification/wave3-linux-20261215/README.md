# Wave 3 — Linux local acceptance record

**Status: local Linux components passed; native/media acceptance not passed and unverified. This is not complete Wave 3 or release acceptance.** Source baseline `6d7fe92`, working branch `feat/wave3-local-delivery`, release **0.1.1 / build 2**. Execution followed W3.0 → W3.1A → W3.1B → W3.2A → W3.2B under [`v3-wave3-spec.md`](../../v3-wave3-spec.md). **W3.3 is excluded.** Native iteration is closed after eight failed attempts; no further native run or recording is scheduled.

## Current result and evidence

| Component | Verified local result | Record / limit |
| :--- | :--- | :--- |
| W3.0 | Contract frozen | Bounded ownership, explicit uninstall, direct native permissions, pinned host contracts |
| W3.1A | **6/6 lifecycle groups; 4/4 upgrade paths** | [Build/lifecycle](current-build.json); Linux private installations, not signed release or foreign lifecycle |
| W3.1B | **5/5 current-binary distribution groups, once** | [Distribution](distribution-current.json); offline archives/rendering and actual asset discovery, not manager publication |
| W3.2A | **Full current-binary Linux fixture passed once, exit 0** | [Plugin](plugin-current.json); native host load/unload remains unverified |
| W3.2B | **Eight native attempts failed, no movie/still** | [Media](media-current.json); driver/docs prepared, native iteration closed, no Light/Dark or Golden-flow acceptance |
| Final performance | **9/9 gates, exit 0** | [Final scope](benchmark-final.json), [exact output](final-benchmark-output.txt); one quiet60s window after all eight native attempts stopped |

The current frozen input is `target/wave3-unaccepted-d7xzh9fn/checkpoint.json`, SHA-256 `8a4551231e59306fba1de5b4ec1d5bb6eccc2cf80b2714db602cce106727db44`; **`accepted:false` remains unchanged**. The coordinator verified all64 recorded build/lifecycle inputs, including existing Rust test sources and install/lifecycle scripts, and both normal stripped release binaries:

| Binary | Bytes | SHA-256 | Strict size limit |
| :--- | ---: | :--- | ---: |
| `lian` | 3,634,888 | `ff8edefc628b3aab3b604c0a540380224041c2d3f2224be8cd449885ffb9970c` | <3,670,016 |
| `liand` | 6,045,360 | `32a033b644e3caf2481f7000c28d380c5d38ae659c7c826ab44479b702b770a6` | <6,291,456 |

Actual build commands were `cargo check --workspace --all-targets` and `cargo build --release -p lian-cli -p liand`, both warning-free. Default Linux GNU release uses lossless relative-relocation packing and explicitly requires **glibc2.36+**. PIE/BIND_NOW/RELRO/unwind, feature set and release profile remain; no new Cargo crates. `LIAN_PACK_RELOCATIONS=0` permits an older-GNU unpacked source build without the same size promise. Windows/macOS/debug paths are unchanged. `Cargo.lock`, `app/` and `docs/v3-strategy.md` were verified unchanged.

### Lifecycle and distribution scope

The final lifecycle run passed genuine pair/receipt/observed-backup/restart, pre-stop unsigned/bad-native refusals, failed-start restoration of the prior pair/ownership and a fresh healthy recovery daemon, exclusive owned uninstall, and inactive-service foreign-daemon retention. `functional_ok`, `footprint_ok` and `cleanup_ok` are true. The driver's fixed **`accepted:false` exit1 is not a component failure**. Eight reached actor records were gone and four direct handles reaped before FD-relative contents cleanup; this is registered-fixture evidence, not all-machine or retroactive cleanup proof. Empty `/data/tmp/lian-lifecycle-a2ac1Z` remains. Explicit isolated Bash startup passed; DEFAULT login startup and signed releases remain unverified.

Current combined/headless archives measure **60,803,608 B /4,747,208 B**. The coordinator verified both archives, digest-only sidecars, three core proof hashes and ten current source hashes. Actual Homebrew/AUR rendering uses the real headless hash, including `.SRCINFO`. Four share/adjacent/env/user discovery cases confirmed **three bundled files, two plugin IDs and eight Spaces**. Twelve captured direct children were reaped, retaining only empty `/data/tmp/lian-w3b-assets-fm4caegt`. Complete historical Desktop/TUI/Web **7/4/128 file** bytes match; this is not a new UI build/launch. Read-lease/CLOEXEC paths were exercised; adversarial lease/unlock-failure injection and native manager execution were not.

### Plugin scope

The final original Linux fixture passed ownership/three negative markers, exact Buffer restoration, overflow/global/native fallback, actual Claude Code **2.1.288 strict validation**, grounded693B Receipt with one redaction, real MCP, pending retention, burst bounds, transient-CLI deadline/disposal, direct-mode return and both native/offline `{}` fallbacks. The coordinator verified report/scope/source-before records, nine current sources and both binaries. Captured cleanup passed:37 entries, zero unknown/unreaped children, only empty `/data/tmp/w3-plugin-run-ztApoW` retained.

The narrow seven-existing-caller correction accepts only an expected early-return **status0/signalnull/EPIPE**, keeping original calls, positive delivery/no-enqueue checks, fallback assertions, timeout and cleanup. **Its acceptance branch was not exercised in the successful run (count0).** Older missing-scalar and recorded EPIPE failures remain preserved; no retroactive cause or new case is claimed. The1252ms/SIGKILL observation applies only to one captured production-adapter CLI deadline, not task Stop or general fixture cleanup. Claude Code private PTY/frame observation did not establish native load/unload; the pinned OpenCode1.19.5 SDK-installing host route was not run.

## Two separately preserved quiet benchmark runs

Both used unchanged `scripts/bench.sh --idle-secs 60`, Python subprocess timing, five warmups,50 measurements per Hook path and the default six-second settle. **Each passed9/9 with exit0**; values are not merged or selected for best performance.

| Measurement | First quiet window, after native attempts1–4 | Final quiet window, after all eight attempts |
| :--- | :--- | :--- |
| Full ordinary CLI median /p95 | 0.61 /0.72ms | **0.63 /0.86ms** |
| Raw UDS median /p95 | 0.066 /0.088ms | **0.050 /0.087ms** |
| `liand` idle RSS | 9,348KiB (9.13MiB) | **9,356KiB (9.14MiB)** |
|60s DB/WAL metadata changes /WS application messages | 0 /0 | **0 /0** |
| Authentication /CORS /authenticated JSON status | Passed | Passed |
| Scope /exact output | [First scope](benchmark-current.json), [first output](benchmark-output.txt) | [Final scope](benchmark-final.json), [final output](final-benchmark-output.txt) |

The final run followed the last warning-free all-target source check, with no concurrent native worker, recorder, other daemon fixture or Rust build. The coordinator read/hash-verified both runs' records, unchanged benchmark source and binary identities. Guarded cleanup and independent read-only original-FD/name/UID1000/0700/empty audits passed; empty `/data/tmp/lian-bench.k5X2Es` and `/data/tmp/lian-bench.viTnHN` remain. No additional signals/removals were performed at audit, and neither run discarded unknown output lines.

Gate decisions use **unrounded medians**: full CLI<0.7ms, raw UDS<0.5ms; displayed values are rounded and p95 is not a gate. DB/WAL metadata is a write proxy, not SQL/syscall tracing; WS excludes startup/control traffic; RSS covers only `liand`. These are warm Linux observations, not cold-start, cross-platform, timing-optimization or native-rendering claims. Headless archive size is separate from the nine script gates.

## Native iteration closed — eight failed attempts, no media

All attempts used a real private daemon, complete historical native Desktop bundle and owned terminal with synthetic inputs. Each original invocation exited1 and reported guarded FD-relative cleanup of237 entries plus a private empty original-root audit. Per-process unknown/unreaped/pidfd counters not persisted by the original driver remain **null**, not invented zeroes. The coordinator verified each newly frozen batch of records; the31 records remain separately preserved. The complete Desktop bundle was not freshly rebuilt.

| Attempt | Captured failure, interpreted only against its executed source |
| :--- | :--- |
|1. Original | Generic command-close failure; subcommand/status/cause not preserved. |
|2. Finite diagnostic | Native `verify-scene`, exit1/probe316: upper geometry-or-PID refusal; no particular window or overlap established. |
|3. Geometry role | Native `scan`, exit1/probe344: captured app absent from bounded AT-SPI root lookup; cause unspecified. |
|4. Startup wait | Six pending-registry observations, then `press-settings`, exit1/probe57: inner tool nonzero OR output above64KiB, tool/condition unknown. |
|5. Inner-tool projection | Six pending observations, then `press-skip-setup`, exit1/probe63: existing3s communication-exception branch before the instrumented status/bound branch; no nested tool metadata. |
|6. Dual-branch projection | `press-skip-setup`, actual pinned `xdotool/mousemove` TimeoutExpired at communicate3s; cached code/output bound unknown/null, no specific flag/GUI cause. |
|7. Guarded pointer | `press-settings`, completed pinned `xdotool/search` status1/output_boundfalse; no narrower cause or complete fallback proof. |
|8. Existing action readiness | **Original5000ms readiness deadline failed**: “Expected owned native label is unavailable”; startup pending6, aggregate pending-search16, causal `command_failure` absent/null. |

The last counter establishes16 observations of the exact pending branch, **not a particular semantic label, window/PID/mapping or platform cause**. No caught probe is recovered as the uncaught command failure. The last cleanup retained empty `/data/tmp/lian-golden-LbrMnR`, device65040/inode926877. Final sources are demo `1bd82c4f…` and helper `0a963bf6…`; all older source-specific failures and hashes remain in [media-current.json](media-current.json).

Source corrections retain semantic Action first, fresh original-scene/Lian-PID/unique named-role target checks, finite pointer-position proof immediately before a separate fallback click, original15s/3s/5000ms deadlines and every positive UI/PID/ROI/privacy/process/FD guard. Read-only exact pending-search refusal returns false only within the existing readiness callback; it is not global nonzero success or action retry. No timeout extension, blind click, force cleanup, discarded-error recovery or product UI change was made.

**No appearance-selected checkpoint, Dark/Golden flow, movie, still, duration/fps, clipboard-flow or native finishing acceptance passed.** W3.2B remains **not passed/unverified**; the final performance pass does not change that result. Native iteration is closed, not pending a ninth run. No README image or hosted video is available.

## Earlier failed checkpoints remain preserved

Eight earlier normal stripped **unpacked** CLI checkpoints failed the unchanged strict<3,670,016B budget:

| Unfinished checkpoint | CLI bytes | Over budget |
| :--- | ---: | ---: |
| Initial lifecycle | 3,720,376 | 50,360 |
| Shared parser/CSPRNG and synchronous Setup | 3,716,248 | 46,232 |
| Coherent captured upgrade/cold future boundary | 3,767,712 | 97,696 |
| Unused-helper removal and preserved symbol diagnostic | 3,767,712 | 97,696 |
| Correctness/slice-reader/cold-launcher changes | 3,759,328 | 89,312 |
| Concrete per-command future selector | 3,755,776 | 85,760 |
| Shared identical JSON Args | 3,754,624 | 84,608 |
| `validate_effects` outlining | 3,754,624 | 84,608 |

See [footprint checkpoints](footprint-checkpoints.json). Unused-helper removal/outlining saved0B; the combined correctness changes saved8,384B without individual attribution, then selector/Args reuse saved3,552/1,152B.38 parser-only help outputs matched; that is not E2E proof. One unstripped symbol diagnostic was preserved and normal release restored; it is not the footprint gate. No feature, dependency, safety check or gate was removed to hide failure.

Earlier source review confirmed full detached prospective profile/launcher receipt bounds, exact optional platform Hook shell with legacy compatibility, and native-image/access preflight before shutdown/replacement. Those source-only checks did not establish runtime acceptance. [Intermediate lifecycle](lifecycle-intermediate.json) and [intermediate distribution](distribution-intermediate.json) preserve their original unaccepted/provisional cleanup and binary scopes.

The first warning-free packed candidate failed genuine swap because deferred asset handoff compared preflight binary entries to refreshed receipt entries. The next candidate passed genuine swap but failed recovery because only binary-row ordering differed in the detached comparison. Its `functional_ok:false`/`cleanup_ok:false` are real failures, not explained away by fixed `accepted:false`; nonempty `/data/tmp/lian-lifecycle-Hb6wWP` remains untouched. Exact-two-owned-binary rebase and symmetric detached comparison normalization were then source-reviewed and verified in the successful current lifecycle run. [Current build/lifecycle](current-build.json) retains all earlier candidate identities, reports and scopes. Historical Wave2 results remain unchanged and do not certify Wave3 source.

## Static checks and remaining unverified gates

- Final `cargo check --manifest-path /data/home/projects/lian/Cargo.toml --workspace --all-targets --locked --offline` passed, exit0/warnings0 (reported0.09s), after all eight native runs stopped. All64 frozen source hashes, both binaries and demo/helper/benchmark sources matched; this is not a foreign build, release rebuild or test-suite execution. Earlier73 Rust/19 app tests are historical runs.
- Scoped syntax/format and six-target **synthetic** renderer checks passed. Dangling-output-symlink preflight, package-assets FD/bounded-inventory/CLOEXEC cleanup, plugin overflow/pending/burst, Windows legacy Startup and benchmark cleanup corrections were source-reviewed. Synthetic foreign payloads prove manifest wiring only, not foreign runtime.
- Offline Cargo metadata/package inventories passed, including both new build scripts. The existing daemon metadata warning remains documented in [offline metadata](offline-metadata.json) and [current build](current-build.json); no package publication was run. Benchmark/demo prerequisites used existing tools, with no SDK/tool installation.
- Patch whitespace checks passed. Earlier full-workspace `cargo fmt --all --check` failed only on unmodified `crates/liand/src/cloud.rs:525`; no full-workspace formatting pass or unrelated fix is claimed.

**Unverified/skipped locally:** Windows/WSL2/Wayland/macOS native runtime and DEFAULT login startup; full release matrix and native manager execution/public channels; Claude Code/OpenCode native load/unload; native reduced-motion, automatic trigger-focus restoration, screen reader/full finishing; signing, publication, remote CI and external hosting. Source/local-fixture checks do not certify these gates. At the 2026-12-15 verification checkpoint, no real profiles/services/global desktop settings, commit/push/tag/signing/publication/upload/recruitment/outreach were changed or performed. Generated archives and native records remain local under ignored `dist/`/`target/`; W3.3 was not processed.
