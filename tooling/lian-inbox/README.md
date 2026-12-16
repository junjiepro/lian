# Lian Inbox for Claude Code

Local status hooks and the existing `lian mcp` server. Requires an already installed Lian CLI on `PATH`; this plugin never downloads a daemon, installs dependencies, invokes a model or enables cloud sync.

## Supported contract

The manifest/exec-form Hook contract targets **Claude Code 2.1.288**. Plugin Hooks and direct settings Hooks are distinct registrations, even when their commands match; native permissions must have one owner.

1. Choose the same `LIAN_DATA_DIR` for setup and Claude Code (omit it for the normal Lian data directory).
2. Explicitly transfer this CLI installation's ordinary Hooks:
   ```sh
   lian setup claude-code --plugin-hooks
   claude --plugin-dir /absolute/path/to/lian/tooling/lian-inbox
   ```
3. The transfer removes only this installation's exact direct ordinary registrations and keeps its **direct native `PermissionRequest`** handler. The plugin contains no PermissionRequest handler.
4. Plugin commands use `lian hook claude-code --plugin-hooks`. A bounded private `lian.hook-owner/v1` marker must match the canonical running CLI and selected data directory in plugin mode. Missing, invalid, direct-mode or other-installation markers skip delivery. Permissions and `--plugin-hooks --wait` always skip; the latter returns `{}`/exit 0 without a native waiter.

Plugin stdin/argument payloads have a strict 256-KiB bound: stdin reads at most limit+1 and rejects overflow rather than parsing a truncated valid prefix. Unsupported complex/global-option plugin forms fail open before Tokio instead of forwarding; plugin+wait still returns `{}`. Ordinary non-plugin Hooks retain their existing pre-Tokio/no-wait behavior. There is no per-Hook Node/Python wrapper or ownership polling. Hook and MCP children inherit `LIAN_DATA_DIR`; no token is placed in this package's configuration. On Windows set `$env:LIAN_DATA_DIR` before both commands; exec-form handlers do not depend on shell quoting.

## Disable / return to direct Hooks

Exit the session launched with `--plugin-dir` (or disable a separately installed plugin with the host's normal controls). Run `lian setup claude-code` to restore this installation's direct ordinary Hooks and direct-mode marker, leaving unrelated/second-installation registrations intact. A still-loaded plugin then skips its Hooks. Product uninstall removes only verified owned registrations/markers; it does not erase shared NSH state or unrelated agent configuration.

Without the explicit handoff, the package is intentionally **MCP-only**. Installing/enabling a plugin does not authorize task actions, process stop, native permissions or cloud upload.

## Local verification

```sh
claude plugin validate --strict --json tooling/lian-inbox
node --experimental-strip-types scripts/plugin-smoke.mjs --bin-dir target/release --claude-host
```

The smoke uses real supplied binaries and isolated HOME/data/config, validates direct↔plugin ownership, rejected markers/native events, MCP, a real session/proof/grounded redacted Receipt and offline/disposal behavior. It does not modify the real user's agent configuration or install a plugin/tool/SDK. Manifest validation is not native startup/load/unload acceptance; those remain separately unverified unless a private host session is actually exercised without a model prompt.

Sources: [plugin manifest](https://code.claude.com/docs/en/plugins-reference), [Hooks](https://code.claude.com/docs/en/hooks), [plugin MCP](https://code.claude.com/docs/en/mcp.md); installed 2.1.288 vendor schema confirms `command`+`args`, `async` and `timeout`. Newer `engines`/`onFailure` fields are deliberately absent.
