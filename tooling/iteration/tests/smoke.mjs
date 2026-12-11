#!/usr/bin/env node
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import process from "node:process";
import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { fileURLToPath } from "node:url";

const exec = promisify(execFile);
const runner = fileURLToPath(new URL("../bin/iteration.mjs", import.meta.url));
const temporary = fs.mkdtempSync(path.join(os.tmpdir(), "iteration-smoke-"));
let count = 0;

async function invoke(root, args, expected = 0) {
  let result;
  try {
    result = { ...await exec(process.execPath, [runner, "--root", root, ...args], { timeout: 20_000 }), code: 0 };
  } catch (error) {
    result = { stdout: error.stdout, stderr: error.stderr, code: error.code };
  }
  assert.equal(result.code, expected, `${args.join(" ")}\n${result.stdout}\n${result.stderr}`);
  return JSON.parse(result.stdout);
}

function write(root, file, value) {
  const target = path.join(root, file);
  fs.mkdirSync(path.dirname(target), { recursive: true });
  fs.writeFileSync(target, typeof value === "string" ? value : `${JSON.stringify(value, null, 2)}\n`);
}

async function fixture(name, checks, options = {}) {
  const root = path.join(temporary, name);
  fs.mkdirSync(root);
  await exec("git", ["init", "--quiet", root]);
  write(root, ".gitignore", ".iteration/state/\n");
  write(root, "README.md", "A real, isolated Node project used to exercise the portable runner.\n");
  write(root, "package.json", { name, private: true, type: "module", scripts: { check: "node check.mjs" } });
  write(root, "payload.txt", "ready\n");
  write(root, "check.mjs", "import assert from 'node:assert/strict'; import fs from 'node:fs'; assert.equal(fs.readFileSync('payload.txt','utf8'), 'ready\\n');\n");
  write(root, ".iteration/project.json", {
    version: 1, id: name, context: ["README.md"],
    checks: checks || [{ id: "node-check", argv: [process.execPath, "check.mjs"], timeout_ms: 5000 }],
    profiles: [{ id: "default", checks: (checks || [{ id: "node-check" }]).map((check) => check.id) }],
    ...options,
  });
  return root;
}

async function contract(root, task = "task") {
  return invoke(root, ["contract", "--task", task, "--goal", "Verify the actual project behavior", "--profile", "default", "--scope", "."]);
}

function evidence(root, result) {
  return JSON.parse(fs.readFileSync(path.join(root, result.evidence_path), "utf8"));
}

function passed(message) {
  count += 1;
  console.log(`ok ${count} - ${message}`);
}

try {
  const nodeProject = await fixture("node-project");
  assert.equal((await invoke(nodeProject, ["validate"])).ok, true);
  await contract(nodeProject);
  const success = await invoke(nodeProject, ["verify", "--task", "task"]);
  assert.equal(success.status, "passed");
  assert.equal(success.approval, "not_granted");
  assert.equal(evidence(nodeProject, success).checks[0].stdout, undefined);
  assert.equal((await invoke(nodeProject, ["status", "--task", "task"])).fresh, true);
  await invoke(nodeProject, ["contract", "--task", "task", "--goal", "Do not replace a frozen contract", "--profile", "default", "--scope", "."], 2);
  passed("real Node project passes, evidence stays fresh and does not grant approval");

  write(nodeProject, "payload.txt", "changed\n");
  assert.equal((await invoke(nodeProject, ["status", "--task", "task"], 1)).status, "stale");
  const failure = await invoke(nodeProject, ["verify", "--task", "task"], 1);
  assert.equal(failure.status, "failed");
  assert.notEqual(evidence(nodeProject, failure).checks[0].exit_code, 0);
  passed("source edits invalidate old evidence and a real assertion produces failure");

  write(nodeProject, "incident.json", {
    version: 1, id: "input-regression", task_id: "task", evidence_ids: [evidence(nodeProject, failure).id],
    expected: "The input remains ready", actual: "The assertion failed", reproduction: "Run the pinned node-check",
  });
  await invoke(nodeProject, ["record", "--kind", "incident", "--file", path.join(nodeProject, "incident.json")]);
  const proposal = {
    version: 1, id: "input-contract", incident_ids: ["input-regression"], status: "candidate",
    hypothesis: "Input expectations were not explicit", change: "Document the input contract", scope: ["README.md"],
    verification: { failure_case: "Changed input fails", normal_case: "Ready input passes" },
    cost: "One small check", rollback: "Remove the trial documentation change",
  };
  write(nodeProject, "proposal.json", proposal);
  await invoke(nodeProject, ["record", "--kind", "proposal", "--file", path.join(nodeProject, "proposal.json")]);
  assert.equal(fs.existsSync(path.join(nodeProject, ".iteration/state/proposals/input-contract.json")), true);
  assert.equal(fs.existsSync(path.join(nodeProject, ".iteration/active")), false);
  write(nodeProject, "proposal.json", { ...proposal, id: "invalid-scope", scope: ["../outside"] });
  await invoke(nodeProject, ["record", "--kind", "proposal", "--file", path.join(nodeProject, "proposal.json")], 2);
  write(nodeProject, "proposal.json", { ...proposal, status: "active", review: { reviewer: "external-reviewer", decision: "approved", reference: "review-1" } });
  await invoke(nodeProject, ["record", "--kind", "proposal", "--file", path.join(nodeProject, "proposal.json")], 2);
  passed("incidents reference real evidence; proposals remain candidates even with claimed review");

  const changedConfig = await fixture("changed-config");
  await contract(changedConfig);
  const configFile = path.join(changedConfig, ".iteration/project.json");
  fs.appendFileSync(configFile, "\n");
  const notRun = await invoke(changedConfig, ["verify", "--task", "task"], 1);
  assert.equal(notRun.recorded_status, "not_run");
  assert.equal(evidence(changedConfig, notRun).checks[0].reason, "project_configuration_changed");
  passed("changing the project configuration cannot silently replace pinned checks");

  const missing = await fixture("missing-tool", [
    { id: "missing", argv: ["iteration-missing-command-8f04f0"], timeout_ms: 1000 },
    { id: "later", argv: [process.execPath, "check.mjs"], timeout_ms: 1000 },
  ]);
  await contract(missing);
  const unavailable = await invoke(missing, ["verify", "--task", "task"], 1);
  assert.equal(unavailable.status, "environment_unavailable");
  assert.equal(evidence(missing, unavailable).checks[1].status, "not_run");
  passed("missing tools and subsequent unexecuted checks cannot appear green");

  const timeout = await fixture("timeout", [{ id: "waiting", argv: [process.execPath, "-e", "setInterval(() => {}, 1000)"], timeout_ms: 150 }]);
  await contract(timeout);
  assert.equal((await invoke(timeout, ["verify", "--task", "task"], 1)).status, "timed_out");
  passed("a real timed-out process is terminated and recorded");

  const mutating = await fixture("mutating", [{ id: "mutating", argv: [process.execPath, "-e", "require('node:fs').writeFileSync('payload.txt', 'mutated')"], timeout_ms: 2000 }]);
  await contract(mutating);
  const invalidated = await invoke(mutating, ["verify", "--task", "task"], 1);
  assert.equal(invalidated.recorded_status, "failed");
  assert.equal(invalidated.status, "stale");
  assert.equal(evidence(mutating, invalidated).checks[0].status, "passed");
  passed("a successful command cannot validate source that changed during execution");

  const observer = await fixture("observer", null, {
    sinks: [{ id: "offline", argv: [process.execPath, "-e", "process.exit(8)"], timeout_ms: 1000 }],
  });
  await contract(observer);
  const observed = await invoke(observer, ["verify", "--task", "task", "--notify"]);
  assert.equal(observed.status, "passed");
  assert.equal(observed.observer_warnings.length, 2);
  passed("observer failures do not override actual verification results");

  const privacy = await fixture("privacy", [{ id: "output", argv: [process.execPath, "-e", "console.log('token=example-sensitive-value')"], timeout_ms: 1000 }]);
  await contract(privacy);
  const captured = await invoke(privacy, ["verify", "--task", "task", "--capture-output"]);
  assert.match(evidence(privacy, captured).checks[0].stdout, /REDACTED/);
  passed("output capture is opt-in and common credential-shaped output is redacted");

  const empty = await fixture("empty", []);
  await invoke(empty, ["validate"], 2);
  const escape = await fixture("escape");
  await invoke(escape, ["contract", "--task", "../escape", "--goal", "Invalid ID", "--profile", "default", "--scope", "."], 2);
  await invoke(escape, ["contract", "--task", "task", "--goal", "Invalid scope", "--profile", "default", "--scope", "../outside"], 2);
  passed("empty verification plans and path traversal are rejected");

  const noGit = path.join(temporary, "no-git");
  fs.mkdirSync(noGit);
  fs.cpSync(path.join(escape, ".iteration"), path.join(noGit, ".iteration"), { recursive: true });
  fs.copyFileSync(path.join(escape, "README.md"), path.join(noGit, "README.md"));
  await invoke(noGit, ["validate"], 2);
  passed("configuration validation checks the supported Git worktree prerequisites");

  if (process.platform !== "win32") {
    const literalPath = ".iteration\\state\\source.txt";
    const literal = await fixture("literal-backslash");
    write(literal, literalPath, "before\n");
    await contract(literal);
    await invoke(literal, ["verify", "--task", "task"]);
    write(literal, literalPath, "after\n");
    assert.equal((await invoke(literal, ["status", "--task", "task"], 1)).status, "stale");
    passed("literal POSIX backslash filenames are not mistaken for ignored state paths");
  }

  console.log(`${count} portable CLI smoke scenarios passed; all temporary projects are isolated.`);
} finally {
  fs.rmSync(temporary, { recursive: true, force: true });
}
