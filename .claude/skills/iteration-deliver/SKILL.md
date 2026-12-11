---
name: iteration-deliver
description: Manually deliver a scoped task using the shared iteration workflow and project verification profiles, without loading a plugin.
disable-model-invocation: true
---

# Iteration Deliver

This is a project entrypoint, not a separate workflow. Do not start another Claude process or require plugin loading.

1. Resolve the repository root as `../../..` from this skill's base directory, not from the current working directory.
2. Read `<repo>/tooling/iteration/skills/deliver/SKILL.md` in full and follow its workflow for the request below. Read the file directly; do not invoke `/iteration:deliver`, which requires the plugin to be loaded.
3. For every path in that shared workflow, use `<repo>/tooling/iteration/skills/deliver` as its skill base directory, not this wrapper's directory. The runner is `<repo>/tooling/iteration/bin/iteration.mjs`; templates are under `<repo>/tooling/iteration/templates/`; pass `<repo>` as `--root`.
4. Keep the shared workflow's manual execution, verification, privacy, and approval boundaries. Do not automatically commit, push, publish, schedule work, or activate rules.

## Request

$ARGUMENTS
