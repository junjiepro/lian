# Workflow audit — 2026-12-17

Initial scope: all five GitHub Actions workflows and their referenced lifecycle, packaging, configuration and diagnostic helpers. Initial local verification used the `fix/workflow-cross-platform` working tree based on `463fa73`, Rust release binaries, and NSH 0.9.0; those changes were subsequently delivered as `cc86d3d`. These results are **not hosted Windows/macOS CI results or publication authorization**. The Windows follow-up below records the later, separate repair and its verification boundaries.

## Lifecycle corrections

- **macOS:** the previous CLI process-identity implementation rejected macOS unconditionally, which discarded the underlying startup error and reported an uncertain child exit. The CLI now uses libproc identity and a retained kqueue exit observer; owned startup children are reaped, and the original stage/error is preserved. Readiness remains bounded by the original absolute deadline.
- **Windows:** canonical extended paths remain the authority for roots, receipts and containment. Only validated ordinary spellings cross PowerShell-provider, COM and User-environment boundaries. Lifecycle failures report bounded stage/type/HRESULT markers without raw exception messages. UTF-8 output no longer depends on an interactive console. The exact operation behind the earlier generic Windows error is **not proven without Windows execution**.
- Native observers are captured before shutdown actions. Endpoint disappearance alone does not prove process exit. Unknown identities/exits retain data and recovery assets; no forced-kill fallback was added.
- Internal process proofs encode native birth stamps as decimal strings, avoiding Windows FILETIME rounding in JavaScript. The hidden controller validates exact PID/image/birth and reports native exit. Proof output is opt-in; ordinary CLI output does not acquire the internal UI marker.
- The Windows receipt spelling extension is recorded in `v3-wave3-spec.md`. Old receipts remain readable and do not gain ownership of additional PATH aliases.

## Per-workflow changes and verification

| Workflow | Corrections | Local verification / remaining boundary |
| --- | --- | --- |
| `ci.yml` | Separate check/test/build diagnostics; strict native/TUI producer digests; safe combined/headless validation; real archived launch and PowerShell 5.1/7 offline installation retained; explicit Windows native exit-code checks; bounded NSH installer download; GTK loader check instead of relying on `ldconfig` in PATH; quiet fail-closed secret scan. | Linux Rust, archive, Native Desktop connection, PTY TUI and Web-security checks passed. Windows PowerShell 5.1/7 and macOS native execution remain unverified. |
| `release.yml` | Resolve one immutable source; pin all build checkouts; synchronize app/workspace/local dependency/lock metadata; propagate producer sidecars; reject missing, corrupt or duplicate publication inputs before output writes; isolate artifact-only runs from release/store keys; preserve legacy daemon feed URLs; validate mobile inventory and native signatures separately; retain owned signing-directory FDs and restore the iOS keychain search list; recheck the remote tag immediately before publication. | Real Linux combined/headless archives and final 9/9 performance/security gates passed. Six-target packaging, mobile SDKs/signatures, NSH's six-target updater manifest, and actual publication remain unverified. |
| `deploy-cloud-web.yml` | Stable/default-branch production admission, prerelease skip, one source-bound version, fail-closed public configuration, explicit Cloudflare production branch, pinned provider CLIs, opt-in GHCR, git-derived names passed as data, matching Docker build/runtime version and port. | Node/container configuration parity and source policy passed. Docker build and Cloudflare/Vercel/GHCR deployment were not run. |
| `deploy-supabase.yml` | Stable/default-branch admission, serialized migrations, scoped credentials, bounded redacted diagnostics and deadlines; advisors remain explicitly informational rather than an undocumented blocking gate. | Supabase CLI **3.5.0** source confirms `link --project-ref ... --yes`, `db push --remote --yes`, and `db advisors --remote`. No CLI authentication, migration or hosted advisors were run. |
| `iteration.yml` | Bounded diagnostics and exact exit codes around the existing validate/smoke commands; validation still does not execute configured checks. | Both local workflow commands and all 12 existing portable smoke scenarios passed. Windows execution remains unverified. |

All five final YAML documents passed unique-key, dependency-DAG, job/step-output reference, working-directory and Bash/sh syntax checks: **15 job definitions, 141 steps, 84 Bash/sh run scripts**. All current MJS/Python helpers and installer shell scripts passed syntax checks. PowerShell parsing requires its native runtime and is not claimed here.

## Contracts that must not drift

### Source and publication

- Manual Release defaults to `publish=false`. With an existing tag, builds use that tag's commit; without one, artifact-only builds use the selected checkout. The resolver never creates a tag.
- Official publication requires an existing exact tag and the Ed25519 key matching the key compiled into the upgrader. Artifact-only runs do not use release/store secrets or create a GitHub Release. Android's default debug signature is still a signature, not a store signature.
- The final remote-tag comparison is best-effort, not an atomic lock. Protect release tags against mutation with repository rules; `target_commitish` is not a tag lock.
- Producer sidecars contain exactly one SHA-256 digest, optionally followed by one newline. Consumers verify them, never repair missing/wrong input digests. Publication output must be an empty ordinary directory.
- `prepare` changes semantic versions but **retains the source-controlled app build number**. Store build-number progression must be managed explicitly in source.

### Mobile and public configuration

- iOS receives the numeric semantic-version core in app/Apple metadata, because NSH 0.9.0 does not normalize prerelease/build suffixes. The full tag remains in source selection and artifact names. Unsigned iOS `.app` ZIPs do not imply device installation or App Store acceptance.
- Signing fixtures use unique private directories, creation-time directory FDs, exclusive files and captured identities. Unknown package exits retain private files/keychains. Dummy-file verification is not real signing verification.
- Public configuration admits modern publishable keys or canonical flat HS256 legacy JWTs with root `role=anon`; this is format/claims admission, **not cryptographic JWT verification**. URLs must be credential-free HTTPS or exact raw HTTP loopback authorities. Node and container rendering use proper parsing/JSON encoding; incomplete generic-container configuration still permits manual setup.
- Public diagnostics bound output, preserve UTF-8 and the actual child exit code, redact credential/URL/header fields and known multiline credential fragments, and contain child GitHub workflow commands. They do not turn failed or unknown execution into success.

### Fixture disposal and performance

- Fixture cleanup uses creation-time parent/root FDs, identity, ownership, mode and marker checks; disposal is FD-relative and no-follow. Empty outer roots remain. Windows fixtures are retained rather than recursively removed by path. Invalid archive members are rejected before extraction writes, including file/link ancestors and case-aliased directories.
- Benchmark measurement is now uniform direct CLI spawn + IPC, independent of optional hyperfine installation and shell-pipeline quoting. It still uses **5 warmups / 50 samples**, CLI median `<0.7 ms`, raw UDS median `<0.5 ms`, the original size/RSS bounds, and the Release workflow's 6-second settle / 15-second idle window. The separate contract's longer 60-second idle observation is not claimed by this run.
- An initial full run failed **8/9** with CLI median **0.75 ms**. Its fixture `/data/tmp/lian-bench.h0ZdwD` remains retained after proven daemon exit. A bounded paired controller comparison measured reference **0.528 ms**, current **0.559 ms**; it did not supersede the initial failure or prove its cause.
- After the uniform measurement/checked synthetic-task removal changes and final binary rebuild, one final full Release-equivalent run passed **9/9**: CLI median **0.54 ms** (p95 **0.73 ms**), raw UDS **0.051 ms**, RSS **9104 KB**, zero DB/WAL metadata changes and zero WS application frames over 15 seconds. No threshold or sample count was relaxed.

## Actual local acceptance

- Workspace `cargo check --workspace --all-targets --locked`: passed on Linux.
- Full existing workspace tests: **76 passed**. The final UI proof-output guard was followed by another successful CLI check/test/build: **10 CLI tests passed**.
- Final release binaries: `lian` **3,655,728 B**, `liand` **6,045,168 B**; both size gates passed.
- NSH check/build and all **20 existing app tests**: passed. Linux desktop, TUI and Web packages were freshly produced. NSH reported a custom Linux-runner build fallback to its prebuilt runner; that warning was not suppressed. The resulting packaged desktop connected successfully to the isolated prefixed endpoint.
- Real final combined/headless archives: checksums, safe extraction, inventory, version, startup/idempotency, expected startup rejection, Web authentication/CORS/one-time bootstrap/cookie, native exit proof and safe cleanup passed. Native Desktop connected without a developer `nsh` executable. Real TUI interaction/exit/terminal restoration passed at **80×24 and 120×36**.
- Public configuration smoke: **17 key cases / 15 URL cases**, Node/container parity and JSON encoding passed. Diagnostics and six-target synthetic manifest/producer/publisher preflight passed; synthetic bytes are not foreign binaries or runtime acceptance.
- **11 archive preflight cases** and FD-bound dummy signing capture/mismatch/exact-file cleanup passed. Real read-only local Git source-policy cases passed without creating tags or contacting the remote publication endpoint.
- Pure process-helper modules type-checked for both macOS targets and Windows GNU. This is not a full foreign-platform build, Windows MSVC verification, or native runtime verification. The older whole-workspace macOS cross-check was blocked by missing foreign C tooling.
- CLI formatting passed. Whole-workspace `cargo fmt --check` still reports an unrelated pre-existing formatting difference in `crates/liand/src/cloud.rs:525`; that file was not changed and no workflow currently runs that command.

Final temporary verification archives (not an official release) are in `/var/tmp/lian-workflow-final-3bgpeR/`:

| Archive | Bytes | SHA-256 |
| --- | ---: | --- |
| `lian-v0.1.1-x86_64-unknown-linux-gnu.tar.gz` | 60,821,287 | `a60f70b0e97c6a16eba061c3cb17c3a4ae1ef464b2c31a69c5a598820c89ecf0` |
| `lian-headless-v0.1.1-x86_64-unknown-linux-gnu.tar.gz` | 4,756,721 | `7df940803af1e62ef969a7c3bbbc5dcf2325e94e747c80877ba7de0923940320` |

`/data` became space-constrained, so final archive/runtime fixtures used `/var/tmp` on the separate filesystem. Old failed fixtures were not deleted. Temporary outputs do not imply persistence across machine lifecycle operations. The initial audit did not perform signing, tagging, publication, deployment, migration, machine stop or broad disk cleanup. Its changes were subsequently committed, merged and pushed to `main` as `cc86d3d` under a separate user request.

## Follow-up — Windows archived PowerShell startup

Baseline: `cc86d3d`; repair branch: `fix/windows-powershell-start`. This verification snapshot was subsequently delivered as `448bec5`; the next follow-up starts from that commit.

### Evidence and correction

- The reported Windows run passed extraction, native/TUI inventory, version, the initial direct daemon start, doctor and the previous daemon's native exit observation. The first `powershell.exe` fresh-start host then returned 0, but the expected `daemon.json` was absent. The old caller discarded successful host output and the pipeline discarded the original startup proof, so the useful diagnostic could not reach the failure report.
- **Confirmed script defects:** a PowerShell host's code 0 is not proof that the native CLI ran or its daemon survived; an invocation error before native execution can leave `$LASTEXITCODE` unset, and `exit $null` can report 0. This is a documented false-success path, **not proof that it caused this particular run**.
- The inline wrapper now resets the native status, makes shell errors terminating, rejects an unset status, and propagates a real nonzero native status. It retains the native `Tee-Object ... | Out-Null` pipeline and ignored stdin, forwards bounded captured output through an explicit UTF-8 byte stream, and requires one original native startup proof. No interactive-console encoding setter was introduced.
- Startup explicitly selects the private data directory. Node binds the existing kernel observer to the **original fresh-start proof**, then checks matching metadata and real doctor health after host close before clearing `unverifiedSpawn`. The later idempotent start no longer supplies replacement cleanup authority. Both stdout and stderr reach bounded, redacted errors when exit/proof/identity/metadata/health verification fails. The smoke also creates and retains its own exclusive `liand.log` descriptor before startup, checkpoints its size after the previous daemon's proven exit, and includes only complete fresh log records on PowerShell startup failure. It reads from that original descriptor rather than reopening a failed path, rejects invalid/truncated/over-64-KB snapshots, redacts before the final 4-KB bound, and closes the descriptor before disposal.
- The environment helper preserves a narrow OS/runtime bootstrap allowlist, deduplicates Windows environment keys, excludes actor profiles and credentials, removes developer NSH search directories, and creates private app-data/config directories. Preserving `PATHEXT`, `ComSpec` and Program Files variables is compatibility hardening, **not an established root cause**: official PowerShell 7.4 and early 6.0 source directly resolve existing absolute files and use executable-extension fallbacks when `PATHEXT` is absent. Windows PowerShell 5.1 itself remains unverified.
- Both Windows hosts now run two short controls through the same environment/cwd/ignored-stdin/pipeline boundary: absolute Node must propagate exit **37**; a nonexistent absolute executable must return a real nonzero code with diagnostics. They still must pass actual fresh daemon startup, survival, idempotency, health and retained native-exit checks. Focused helper checks also run in the CI and Release native build matrices.
- Native PID/image/birth validation, startup/exit deadlines, no-forced-kill rules, privacy admission, performance gates and failure-fixture retention are unchanged. Unknown startup is not reclassified as success, and failed Windows roots are not recursively deleted.

### Follow-up local verification

- All current MJS helper syntax, Python AST parsing and the existing shell syntax commands: passed. Environment/quoting/status/proof/duplicate-proof/diagnostic checks and the existing public diagnostic smoke: passed, including exact exit 7/0 and short/multiline credential redaction. Owned-log tests also passed: replacement paths are not reopened, only post-checkpoint complete records are included, and invalid/truncated/oversized snapshots are omitted.
- The unchanged `cc86d3d` Rust binaries from the actual combined archive passed the changed launcher: inventory/version, startup/idempotency, Web authentication/CORS/bootstrap/cookie, expected failure, original native exit proof and safe owned-content disposal. TUI interaction/exit/restoration passed at **80×24 and 120×36**. The actual headless archive passed its independent runtime path. This was not a Rust rebuild or a new publication.
- Both workflow diffs were verified to be exactly one correctly indented scalar helper-step insertion, and the new commands passed Bash syntax. The baseline's full YAML audit above remains historical; a fresh full YAML parse was **not run**, because neither local Python interpreter has a YAML parser and no additional tooling was installed.
- Prospective tracked/new-file configuration guardrails and `git diff --check`: passed without printing matching private values.
- **Remaining boundary:** no native Windows PowerShell 5.1/7 or macOS execution was available. The exact cause of the reported post-host metadata disappearance is still unproven. The repair closes the demonstrated false-success/diagnostic/proof boundary and makes the next matching Windows run classify the failure automatically; it does not claim that Windows CI has passed.
- At the time of this verification snapshot, no follow-up commit, merge, push, tag, signing, publication, deployment, migration, machine lifecycle operation or broad disk cleanup had been performed.

References: [PowerShell exit semantics](https://learn.microsoft.com/en-us/powershell/module/microsoft.powershell.core/about/about_language_keywords?view=powershell-5.1#exit), [absolute-path command discovery](https://github.com/PowerShell/PowerShell/blob/v7.4.0/src/System.Management.Automation/engine/CommandSearcher.cs#L594-L663), [executable-extension fallback](https://github.com/PowerShell/PowerShell/blob/v7.4.0/src/System.Management.Automation/engine/NativeCommandProcessor.cs#L1678-L1705).

## Second follow-up — PowerShell native-exit control (2026-12-18)

Baseline: `448bec5`; local changes are directly on `main`, as requested.

- The complete new Windows log identifies **`windows-ps-native-exit:powershell.exe`**: the first new absolute-Node exit-37 control reaches the 15-second command deadline. Initial direct daemon startup/idempotency/doctor precede and passed this control. The run has **not** reached fresh PowerShell daemon startup or native Desktop launch. Rust daemon/service changes are therefore outside this repair.
- The old launcher provided `stdio[0]='ignore'`. On Windows, libuv represents that as an inheritable `NUL` device, not an owned pipe with EOF. The launch runner now creates a real stdin pipe and immediately ends it without a payload, matching the existing installer pattern (`RedirectStandardInput=true`, then `StandardInput.Close()`). Output remains piped and drained. This removes the handle-type ambiguity; **no source or local Windows execution establishes NUL as the proven cause of this particular hang**.
- The original `-NoProfile -NonInteractive -Command`, native `Tee-Object ... | Out-Null`, exit-37/missing-executable controls, startup proof and kernel observer are retained. Script-only `native.begin` / `native.complete` markers locate host entry versus pipeline completion; `$LASTEXITCODE` is captured before the completion marker.
- Timeout diagnostics retain the immutable invocation stage, executable, PID, exit/signal, process-exit event, stdin EOF/error, stdout/stderr end flags and last PowerShell phase. Both output streams are bounded and redacted. Final errors keep their `launch.<stage>` prefix on a single line, so a public wrapper's last-lines summary cannot discard the stage in favor of a stack trace.
- A closed-output error still fails; a timeout only unreferences handles and retains the owned child and assets. There is no forced kill, output-pipe destruction, larger deadline or skipped Windows check. The normal 15-second command bound and shorter existing UI bounds are unchanged.
- Focused real-child checks passed: a Node child explicitly reads EOF and returns **37**; a deliberately slow child produces a bounded, redacted timeout with state flags, remains retained, and then exits naturally before test-fixture disposal. Existing owned-log replacement/checkpoint/bounds checks and public diagnostic smoke also passed. All current MJS helpers passed syntax checks.
- Actual unchanged Linux combined and headless archives passed the new runner: inventory/version, daemon health/idempotency, Web security, expected startup rejection, retained native exit proof and safe disposal. TUI interaction/exit/restoration passed at **80×24 and 120×36**. No Rust binary or app source changed.
- **Unverified:** Windows PowerShell 5.1/7 execution and a fresh hosted Windows CI result. The complete stage is known; the change is a supported invocation correction, not a claim that Windows CI has passed. Public Actions metadata was readable, but authenticated raw logs were unavailable; no permission or credential boundary was bypassed.
- At the time of this verification snapshot, these second-follow-up changes had not been committed or pushed. No tag, signing, publication, deployment, migration, machine lifecycle action or broad disk cleanup was performed.

References: [Node subprocess stdin/EOF](https://github.com/nodejs/node/blob/v22.0.0/doc/api/child_process.md#L1695-L1709), [Windows libuv NUL/pipe handles](https://github.com/libuv/libuv/blob/v1.48.0/src/win/process-stdio.c#L146-L252), [PowerShell native pipeline completion](https://github.com/PowerShell/PowerShell/blob/v7.4.0/src/System.Management.Automation/engine/NativeCommandProcessor.cs#L882-L897).
