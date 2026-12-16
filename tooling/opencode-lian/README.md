# OpenCode → Lian

A dependency-free, server-only **OpenCode 1.19.5** adapter. It observes bounded session/permission metadata and invokes the already installed `lian hook opencode` with exact argv and JSON stdin. No SDK runtime import, model call, tool interception, automatic approval, daemon download or cloud upload.

## Configure the supported V1 host

Use an absolute local package directory and the **singular `plugin`** configuration field:

```json
{
  "plugin": [
    ["/absolute/path/to/lian/tooling/opencode-lian", {
      "data_dir": "/absolute/path/to/lian-data",
      "lian_bin": "/absolute/path/to/lian"
    }]
  ]
}
```

Both options are optional. `data_dir` overrides inherited `LIAN_DATA_DIR`; `lian_bin` defaults to `lian` on `PATH` and, when explicit, must be an absolute path ending in `lian`/`lian.exe`. In Windows JSON escape backslashes. Do not put a token or shell command in the options. Disable by removing only this exact configuration entry and using the host's normal instance reload/disposal; keep other plugins/configuration intact.

The package exports the pinned V1 `{ id, server }` module with `event({event})` and `dispose()`. It does **not** assume the unversioned documentation's newer `Plugin.define` or plural `plugins` API. Local development paths bypass the host's package-engine check, so the recorded version is still important.

## Bounds and privacy

- At most 64 session records, 32 queued latest-session updates and 2 concurrent CLI children; one active child per session preserves update order. Capacity eviction removes only genuinely unblocked records, never known pending/overflow state. If every slot is blocked, new observations are dropped conservatively rather than forgetting a blocker.
- At most 16 KiB per JSON message; IDs ≤192 bytes, paths ≤4,096 bytes and titles ≤240 characters. Credential-shaped titles fall back to a generic label.
- Only session identity/directory/short title/status/parent and the normalized event are forwarded. Message bodies, tool inputs/outputs, permission metadata, credentials and arbitrary event objects are not forwarded. Child environments are restricted to system/path/data-directory plumbing.
- Native permission events are **observation only**, never an approval transport. Pending requests stay visible through busy updates; bounded overflow is conservatively retained until an authoritative idle/error event.
- Queued work is best-effort and coalesced/dropped at its bound, not an unbounded audit log. Each CLI has a one-second deadline with bounded owned-child cleanup. Disposal discards queued work and reaps only captured children. No background polling or idle state writes.

## Local acceptance and host boundary

```sh
node --experimental-strip-types scripts/plugin-smoke.mjs --bin-dir target/release
```

This drives the adapter against a real private daemon, creates an owned transcript/proof/Receipt, and checks permission filtering, pending-state retention under capacity pressure and offline fallback. A fresh 64-event burst drains before disposal; fixture instrumentation measures real `spawn`→`close` outstanding CLI handles and delivered tasks (not CPU-runnable process count). A separate captured Linux CLI pause exercises the deadline; disposal/post-disposal checks remain separate. No production test API or fake child is added. These fixtures are not native host compatibility proof.

**Actual host runtime remains unverified until exercised without installation:** the pinned 1.19.5 host schedules `@opencode-ai/plugin` dependency installation for configuration directories, even for a dependency-free local adapter. The smoke intentionally does not launch that installing host or silently fetch an SDK. A separate authorized install-free native-host route is required; do not use `--pure`, which disables the plugin under test.

Pinned sources: [PluginInput/Hook types](https://github.com/anomalyco/opencode/blob/v1.19.5/packages/plugin/src/index.ts), [V1 loader/event/dispose](https://github.com/anomalyco/opencode/blob/v1.19.5/packages/opencode/src/plugin/index.ts), [package entry selection](https://github.com/anomalyco/opencode/blob/v1.19.5/packages/opencode/src/plugin/shared.ts), [actual bridged event schema](https://github.com/anomalyco/opencode/blob/v1.19.5/packages/sdk/js/src/v2/gen/types.gen.ts), [config dependency installation](https://github.com/anomalyco/opencode/blob/v1.19.5/packages/opencode/src/config/config.ts).
