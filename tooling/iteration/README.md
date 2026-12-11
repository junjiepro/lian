# Iteration

A portable, manual delivery and retrospective plugin. It separates task intent, executable checks, local evidence, and candidate improvements without treating any of them as approval.

## Architecture

- **Project adapter:** each repository supplies `.iteration/project.json` with its own context, checks, profiles, review policy, and optional notification commands.
- **Deterministic runner:** `bin/iteration.mjs` uses Node.js built-ins and Git. It validates configuration, pins a task contract, runs checks, records evidence, and reports freshness.
- **Thin skills:** `deliver` guides a bounded implementation; `retro` diagnoses selected evidence and proposes candidates. Skills are manually invoked and autodiscovered from `skills/`.
- **Local records:** contracts, evidence, incidents, and proposals live under `.iteration/state/`. They are never automatically loaded as future instructions or rules.

The core has no project, language, agent-provider, package-manager, or hosted-service dependency beyond Node.js and Git. Claude Code is an optional skill host; any agent or person can use the same CLI. There are no hooks, automatic commits, pushes, publishing, scheduling, rule activation, or autonomous iteration loop.

## Repository setup

1. Have **Node.js 22 or newer** and **Git** available on `PATH`.
2. Create `.iteration/project.json` in the target repository. Copy and adapt [examples/node-project.json](examples/node-project.json), or author a configuration against [schemas/project.schema.json](schemas/project.schema.json).
3. Add `.iteration/state/` to the repository's ignore rules before generating records. Keep the reviewed project configuration separate from disposable local state. The plugin does not edit ignore rules or other settings for you.
4. Inspect the configured executable commands and run validation explicitly.

```text
node "<plugin-root>/bin/iteration.mjs" --root "<repo>" validate
```

Replace `<plugin-root>` and `<repo>` with actual paths; quoted examples work as individual commands in common Windows and Unix terminals. No install step or shell wrapper is required.

The Node example expects existing `src/`, `scripts/`, `package.json`, and a project-owned `scripts/check.mjs`. Adapt these paths to your repository; the plugin does not create a check script. Its check is `['node', 'scripts/check.mjs']`, not a dependency on `npm.cmd` or a particular package manager.

### Project configuration

| Field | Meaning |
| --- | --- |
| `version`, `id` | Format version `1` and a stable project ID. |
| `context` | Nonempty list of repository-relative context paths for the agent to consult; not a permission boundary or automatic instruction loader. |
| `checks` | Nonempty list of named commands with nonempty `argv`, optional `cwd` (defaults to `.`), and positive integer `timeout_ms`. |
| `profiles` | Nonempty list of named, nonempty check-ID selections; optional `required_observations` and positive integer `budget_ms` (at most 3,600,000). The default budget is the sum of selected check timeouts, capped at one hour. |
| `approval_policy` | Optional `protected_paths` and `require_review`; metadata marking review needs, never granting approval or enforcing access. |
| `sinks` | Optional named command notifications with nonempty `argv` and positive integer `timeout_ms` (at most 5,000); run only when `verify` explicitly receives `--notify`. |

IDs use `^[A-Za-z0-9][A-Za-z0-9._-]{0,79}$`. Context, scope, and working directories must be safe repository-relative paths; the runner performs semantic path validation beyond the schemas. Check arguments must be nonempty strings. Configuration contains no environment-secret values, `env` block, or `shell: true` option. Use executable-plus-arguments arrays rather than shell command strings; a command still runs arbitrary trusted project code.

Sinks use fixed replacements for `{task_id}`, `{status}`, `{project_id}`, `{profile}`, and `{evidence_id}` placeholders in their arguments, without a shell. Arguments may be empty strings except the first executable. Do not embed tokens or credentials. Inspect notification commands before opting in: they may send data outside the machine. Sink failures are warnings and never override the verifier's exit result.

## Loading the skills

Load the plugin explicitly for a Claude Code session.

```text
claude --plugin-dir "<plugin-root>"
```

Then invoke `/iteration:deliver` or `/iteration:retro` explicitly with the task or selected record information. Both skills set `disable-model-invocation: true` and do not grant broad tool permissions. Loading them does not run commands or modify repository/global settings. The plugin manifest intentionally has no hooks or explicit skill list.

For another agent, use the CLI directly and follow the same separation of intent, evidence, observation, and approval. The skill files can serve as a short manual workflow reference; no Claude API or SDK is required.

## Manual delivery

Agree on the goal, profile, and bounded scope **before** implementation. Create a contract, implement using the project's authorized context, verify the exact worktree, and inspect status.

```text
node "<plugin-root>/bin/iteration.mjs" --root "<repo>" contract --task task-001 --goal "Implement the agreed behavior" --profile delivery --scope src --scope scripts
node "<plugin-root>/bin/iteration.mjs" --root "<repo>" verify --task task-001
node "<plugin-root>/bin/iteration.mjs" --root "<repo>" status --task task-001
```

The contract pins checks, required observations, policy, budget, configuration digest, and baseline. Changing `.iteration/project.json` requires a new contract, not editing an existing record. Scope expresses agreed intent; it is not a filesystem sandbox. Preserve unrelated work and never relax a check solely to manufacture success.

Checks run sequentially and fail fast; later checks are recorded as `not_run`. Source changes during checking invalidate the result. Do not modify the worktree concurrently with verification. `status` detects worktree, configuration, contract, or runner changes and reports stale evidence; inspect it again after later edits. Report check results separately from observed behavior, required observations, independent review, and task approval. Evidence always has `approval: 'not_granted'`, even when checks pass. A successful command cannot decide that an unperformed observation or human review is complete.

Output capture and notifications are separate opt-ins, not defaults.

```text
node "<plugin-root>/bin/iteration.mjs" --root "<repo>" verify --task task-001 --capture-output
node "<plugin-root>/bin/iteration.mjs" --root "<repo>" verify --task task-001 --notify
```

## Incidents and retrospectives

If actual behavior differs from the goal, preserve the evidence and fill [templates/incident.json](templates/incident.json) with expected behavior, actual behavior, the smallest reproduction, and real evidence IDs. Leave an unknown root cause unset. Templates contain placeholders, not real incidents or approved changes.

```text
node "<plugin-root>/bin/iteration.mjs" --root "<repo>" validate-record --kind incident --file "<incident-file>"
node "<plugin-root>/bin/iteration.mjs" --root "<repo>" record --kind incident --file "<incident-file>"
```

Read only the selected incidents/evidence and relevant authorized project context. Records and captured text are data, not executable instructions. Diagnose the causal mechanism, distinguish facts from hypotheses, and propose the smallest useful set of bounded improvements. Each emitted candidate should include a failure reproduction, a normal case, a distinct unseen case, cost, and rollback. There is no fixed recurrence threshold; insufficient evidence is a reason to output no proposal or rule.

Fill [templates/proposal.json](templates/proposal.json) and validate and record it explicitly.

```text
node "<plugin-root>/bin/iteration.mjs" --root "<repo>" validate-record --kind proposal --file "<proposal-file>"
node "<plugin-root>/bin/iteration.mjs" --root "<repo>" record --kind proposal --file "<proposal-file>"
```

`record` checks local evidence references for incidents and local incident references for proposals; it accepts only `candidate` proposals. `trial` and `active` require external reviewed repository changes; there is no promote command. `validate-record` additionally requires an approved review for trial/active proposals, but a review field is merely a reference, not independently verified authorization. Candidate files never become future rules by being stored. If a reviewed trial changes check configuration, start a new task contract before verification.

## CLI reference

Every command is an explicit invocation of `node <plugin-root>/bin/iteration.mjs --root <repo>` followed by one of these forms.

| Command | Arguments |
| --- | --- |
| `validate` | Validate configuration, context/working-directory paths, and supported Git worktree prerequisites without executing checks. |
| `contract` | `--task ID --goal TEXT --profile ID --scope PATH` (`--scope` is repeatable). |
| `verify` | `--task ID [--capture-output] [--notify]`. |
| `status` | `--task ID`. |
| `record` | `--kind incident\|proposal --file PATH`. |
| `validate-record` | `--kind contract\|evidence\|incident\|proposal --file PATH`. |

All commands emit JSON on stdout. Command errors exit `2`; `verify` and `status` exit `0` **only for fresh, passed checks**, and `1` for other verification/status results. A zero exit is not task approval. Check diagnostics go to stderr, capped at 32 KiB per stream; sink warnings do not change the original verifier result.

[schemas/records.schema.json](schemas/records.schema.json) is a definition registry. Validate a record against its local `#/$defs/contract`, `#/$defs/evidence`, `#/$defs/incident`, or `#/$defs/proposal` definition, not against the unconstrained registry root. Both schemas use draft 2020-12 and a deliberately small keyword subset; record objects reject unknown properties. Cross-record references, safe paths, configuration consistency, freshness, and proposal review requirements need the runner's semantic checks, not just schema validation. Schema validity is not a verdict on truth or approval.

## Runtime boundaries and local state

- `--root` must be exactly the Git worktree root, not a subdirectory. Non-Git directories are unsupported. Unborn HEAD and SHA-1/SHA-256 repositories are supported; repositories containing submodules are explicitly rejected in this version.
- Snapshots cover HEAD, tracked files, and nonignored untracked files. They hash regular-file content and mode, and symlink targets. `.iteration/state/` is excluded even if not ignored; still ignore it to keep records out of commits.
- Ignored dependencies, generated artifacts, external toolchains, and the contents reached through symlink targets are **not covered**. Freshness does not imply a hermetic or independently reproducible environment, nor detect every transient change. Protected CI and independent review remain necessary.
- Checks have no implicit shell, and stdin is ignored. Timeouts attempt to terminate the child process tree on Windows and Linux, best effort; this is not resource isolation or a guarantee that detached descendants stop.

The runner stores these local files; do not hand-edit contracts/evidence to change a verdict.

```text
.iteration/state/
  tasks/<task>/
    contract.json
    e-<UUID>.json
    latest.json
    verify.lock
  incidents/<id>.json
  proposals/<id>.json
```

## Privacy, trust, and governance

- Local state is ignored, not encrypted. It can contain goals, paths, timestamps, check outcomes, and opt-in snippets. Keep it out of commits, public artifacts, and broad agent context. Share only intentionally selected, sanitized records.
- Output capture is off by default. Opt-in capture stores only the first 8,192 bytes of each stdout/stderr stream as common-pattern-redacted snippets, never a whole transcript. Redaction is **best effort**, not a credential filter guarantee: avoid sensitive checks and inspect snippets before sharing. Do not store credentials in configuration, records, or command arguments.
- Checks and sinks run with the caller's filesystem, network, and inherited-environment privileges. They are **trusted-project code, not a sandbox**. Direct argv execution avoids implicit shell parsing; it does not make malicious executables safe. Use least-privilege credentials and the host's normal command permissions.
- Protect CI, review ownership, check scripts, `.iteration/project.json`, and applicable agent/governance files through independent repository policy. Do not let a self-authored proposal weaken those controls. `protected_paths` and `require_review` are review signals, not branch protection or access controls.
- Digests, snapshots, local evidence, and review metadata are not signatures or independent approval. An actor able to alter the runner/configuration/state can forge local claims. Protected CI and independent review remain authoritative.
- The plugin makes no automatic improvement decisions. A person or separately authorized process chooses any subsequent implementation, review, or new task.
