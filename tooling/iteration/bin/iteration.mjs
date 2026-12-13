#!/usr/bin/env node
import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { spawn, execFileSync } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import { fileURLToPath } from "node:url";

const pluginRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const ID = /^[A-Za-z0-9][A-Za-z0-9._-]{0,79}$/;
const MAX_BUDGET = 3_600_000;
const OUTPUT_LIMIT = 8192;
const commands = {
  validate: [],
  contract: ["task", "goal", "profile", "scope"],
  verify: ["task", "capture-output", "notify"],
  status: ["task"],
  record: ["kind", "file"],
  "validate-record": ["kind", "file"],
};

function hash(value) {
  return createHash("sha256").update(value).digest("hex");
}

function parseArgs(argv) {
  const args = { root: process.cwd(), scope: [] };
  for (let i = 0; i < argv.length; i += 1) {
    const value = argv[i];
    if (!value.startsWith("--")) {
      if (args.command) throw new Error(`Unexpected argument: ${value}`);
      args.command = value;
      continue;
    }
    const key = value.slice(2);
    if (["help", "capture-output", "notify"].includes(key)) {
      args[key] = true;
    } else if (["root", "task", "goal", "profile", "scope", "kind", "file"].includes(key)) {
      const next = argv[++i];
      if (!next || next.startsWith("--")) throw new Error(`Missing value for --${key}`);
      if (key === "scope") args.scope.push(next);
      else {
        if (key !== "root" && args[key] !== undefined) throw new Error(`Duplicate --${key}`);
        args[key] = next;
      }
    } else throw new Error(`Unknown option: ${value}`);
  }
  if (args.help) return args;
  if (!Object.hasOwn(commands, args.command)) throw new Error("Expected validate, contract, verify, status, record or validate-record");
  for (const key of Object.keys(args)) {
    if (!["command", "root", "scope"].includes(key) && !commands[args.command].includes(key)) {
      throw new Error(`--${key} is not valid for ${args.command}`);
    }
  }
  if (args.scope.length && args.command !== "contract") throw new Error("--scope is only valid for contract");
  return args;
}

function required(args, key) {
  if (!args[key]) throw new Error(`Missing --${key}`);
  return args[key];
}

function safeId(value) {
  if (typeof value !== "string" || !ID.test(value) || /[\r\n]/.test(value)) throw new Error(`Invalid ID: ${value}`);
  return value;
}

function validateSchema(value, schema, root = schema, location = "record") {
  if (schema.$ref) {
    if (!schema.$ref.startsWith("#/")) throw new Error("Only local schema references are supported");
    const target = schema.$ref.slice(2).split("/").reduce((item, key) => item?.[key], root);
    if (!target) throw new Error(`Unknown schema reference: ${schema.$ref}`);
    return validateSchema(value, target, root, location);
  }
  const actual = value === null ? "null" : Array.isArray(value) ? "array" : typeof value;
  if (schema.type) {
    const types = Array.isArray(schema.type) ? schema.type : [schema.type];
    if (!types.some((type) => type === actual || (type === "integer" && Number.isInteger(value)))) {
      throw new Error(`${location}: expected ${types.join(" or ")}`);
    }
  }
  if (Object.hasOwn(schema, "const") && value !== schema.const) throw new Error(`${location}: invalid constant`);
  if (schema.enum && !schema.enum.includes(value)) throw new Error(`${location}: unsupported value`);
  if (typeof value === "string") {
    if (schema.minLength !== undefined && value.length < schema.minLength) throw new Error(`${location}: empty string`);
    if (schema.pattern && !new RegExp(schema.pattern).test(value)) throw new Error(`${location}: invalid format`);
    if (schema.format === "date-time" && (!/^\d{4}-\d{2}-\d{2}T/.test(value) || !Number.isFinite(Date.parse(value)))) {
      throw new Error(`${location}: expected an ISO timestamp`);
    }
  }
  if (typeof value === "number") {
    if (!Number.isFinite(value) || (schema.minimum !== undefined && value < schema.minimum) || (schema.maximum !== undefined && value > schema.maximum)) {
      throw new Error(`${location}: number out of range`);
    }
  }
  if (Array.isArray(value)) {
    if (schema.minItems !== undefined && value.length < schema.minItems) throw new Error(`${location}: not enough items`);
    if (schema.items) value.forEach((item, index) => validateSchema(item, schema.items, root, `${location}[${index}]`));
  } else if (value && typeof value === "object") {
    for (const key of schema.required || []) {
      if (!Object.hasOwn(value, key)) throw new Error(`${location}.${key}: required`);
    }
    for (const [key, item] of Object.entries(value)) {
      if (schema.properties?.[key]) validateSchema(item, schema.properties[key], root, `${location}.${key}`);
      else if (schema.additionalProperties === false) throw new Error(`${location}.${key}: unknown field`);
      else if (schema.additionalProperties && typeof schema.additionalProperties === "object") validateSchema(item, schema.additionalProperties, root, `${location}.${key}`);
    }
  }
}

function readJson(file) {
  const raw = fs.readFileSync(file, "utf8");
  return { value: JSON.parse(raw), digest: hash(raw) };
}

function recordSchema(kind) {
  if (!["contract", "evidence", "incident", "proposal"].includes(kind)) throw new Error("Unknown record kind");
  const schema = readJson(path.join(pluginRoot, "schemas/records.schema.json")).value;
  return { schema, entry: { $ref: `#/$defs/${kind}` } };
}

function validateRecord(kind, value) {
  const { schema, entry } = recordSchema(kind);
  validateSchema(value, entry, schema);
  for (const key of ["id", "task_id", "project_id", "profile"]) {
    if (Object.hasOwn(value, key)) safeId(value[key]);
  }
  for (const key of ["evidence_ids", "incident_ids"]) value[key]?.forEach(safeId);
  if (["contract", "proposal"].includes(kind)) value.scope.forEach(relativePath);
  if (kind === "evidence") {
    if (new Set(value.checks.map((check) => check.id)).size !== value.checks.length) throw new Error("Duplicate evidence check IDs");
    if (value.checks.some((check) => check.status === "passed" && (check.exit_code !== 0 || check.signal !== null))) throw new Error("Passed checks must have zero exit code and no terminating signal");
    if (value.status === "passed" && (value.checks.some((check) => check.status !== "passed") || value.snapshot.fingerprint !== value.final_snapshot.fingerprint)) throw new Error("Passed evidence must contain passing checks for an unchanged worktree");
  }
  if (kind === "proposal" && ["trial", "active"].includes(value.status) && value.review?.decision !== "approved") {
    throw new Error("Trial and active proposals require an approved review reference; this is metadata, not proof of authorization");
  }
}

const realpath = (target) => fs.realpathSync.native(target);

function inside(root, file) {
  const relative = path.relative(root, file);
  return relative === "" || (!relative.startsWith(`..${path.sep}`) && relative !== ".." && !path.isAbsolute(relative));
}

function relativePath(relative) {
  if (typeof relative !== "string" || !relative || relative.includes("\0") || path.isAbsolute(relative) || path.win32.isAbsolute(relative) || /^[A-Za-z]:/.test(relative)) throw new Error("Expected a repository-relative path");
  const normalized = relative.replaceAll("\\", "/");
  if (normalized.split("/").includes("..")) throw new Error("Parent traversal is not allowed");
  return normalized;
}

function repoPath(root, relative, mustExist = false) {
  const target = path.resolve(root, relativePath(relative));
  let existing = target;
  while (!fs.existsSync(existing)) {
    const parent = path.dirname(existing);
    if (parent === existing) throw new Error("Cannot resolve repository path");
    existing = parent;
  }
  if (!inside(root, realpath(existing))) throw new Error("Repository path escapes through a symlink");
  if (mustExist && !fs.existsSync(target)) throw new Error(`Missing repository path: ${relative}`);
  return target;
}

function managedPath(root, parts, directory = false) {
  const segments = [".iteration", "state", ...parts];
  let current = root;
  for (const [index, segment] of segments.entries()) {
    current = path.join(current, segment);
    let stat;
    try { stat = fs.lstatSync(current); }
    catch (error) { if (error.code !== "ENOENT") throw error; }
    if (stat?.isSymbolicLink()) throw new Error("State paths must not be symlinks");
    if (directory || index < segments.length - 1) {
      if (!stat) fs.mkdirSync(current);
      else if (!stat.isDirectory()) throw new Error("State path is not a directory");
    }
  }
  return current;
}

function writeJson(file, value, exclusive = false) {
  const content = `${JSON.stringify(value, null, 2)}\n`;
  if (exclusive) {
    fs.writeFileSync(file, content, { flag: "wx", mode: 0o600 });
    return;
  }
  if (fs.existsSync(file) && fs.lstatSync(file).isSymbolicLink()) throw new Error("Refusing to replace a symlink");
  const temporary = `${file}.${randomUUID()}.tmp`;
  try {
    fs.writeFileSync(temporary, content, { flag: "wx", mode: 0o600 });
    fs.renameSync(temporary, file);
  } finally {
    if (fs.existsSync(temporary)) fs.unlinkSync(temporary);
  }
}

function git(root, args) {
  return execFileSync("git", ["-C", root, ...args], { maxBuffer: 16 * 1024 * 1024, stdio: ["ignore", "pipe", "pipe"] });
}

function snapshot(root) {
  const top = realpath(git(root, ["rev-parse", "--show-toplevel"]).toString().trim());
  if (top !== root) throw new Error("--root must be the Git worktree root");
  let head = "unborn";
  try { head = git(root, ["rev-parse", "--verify", "HEAD"]).toString().trim(); } catch { /* A new repository has no HEAD yet. */ }
  const stages = git(root, ["ls-files", "--stage", "-z"]).toString().split("\0");
  if (stages.some((entry) => entry.startsWith("160000 "))) throw new Error("Submodules are not supported by the first-version snapshotter");
  const list = () => [...new Set(git(root, ["ls-files", "--cached", "--others", "--exclude-standard", "-z"]).toString().split("\0").filter((file) => file && !file.startsWith(".iteration/state/")))].sort();
  const files = list();
  const digest = createHash("sha256");
  digest.update(`${head}\0`);
  for (const file of files) {
    const absolute = path.join(root, file);
    digest.update(`${file}\0`);
    let stat;
    try { stat = fs.lstatSync(absolute); } catch (error) {
      if (error.code !== "ENOENT") throw error;
      digest.update("deleted\0");
      continue;
    }
    if (stat.isSymbolicLink()) {
      digest.update(`link\0${fs.readlinkSync(absolute)}\0`);
    } else if (stat.isFile()) {
      if (!inside(root, realpath(absolute))) throw new Error("Tracked file escapes the worktree through a symlink");
      digest.update(`file:${stat.mode & 0o111}:${stat.size}\0`);
      const fd = fs.openSync(absolute, "r");
      const buffer = Buffer.alloc(64 * 1024);
      try {
        let count;
        while ((count = fs.readSync(fd, buffer, 0, buffer.length, null)) > 0) digest.update(buffer.subarray(0, count));
      } finally { fs.closeSync(fd); }
      const after = fs.lstatSync(absolute);
      if (after.size !== stat.size || after.mtimeMs !== stat.mtimeMs || after.ctimeMs !== stat.ctimeMs) throw new Error("Worktree changed while taking a snapshot; retry when edits stop");
      digest.update("\0");
    } else throw new Error("Only regular files and symlinks are supported in worktree snapshots");
  }
  if (JSON.stringify(files) !== JSON.stringify(list())) throw new Error("Worktree file list changed while taking a snapshot");
  return { head, fingerprint: digest.digest("hex") };
}

function runnerDigest() {
  return hash(Buffer.concat(["bin/iteration.mjs", "schemas/project.schema.json", "schemas/records.schema.json"].map((file) => fs.readFileSync(path.join(pluginRoot, file)))));
}

function loadProject(root) {
  const document = readJson(repoPath(root, ".iteration/project.json", true));
  const schema = readJson(path.join(pluginRoot, "schemas/project.schema.json")).value;
  validateSchema(document.value, schema);
  const project = document.value;
  const unique = (items, label) => {
    items.forEach((item) => safeId(item.id));
    if (new Set(items.map((item) => item.id)).size !== items.length) throw new Error(`Duplicate ${label} IDs`);
  };
  unique(project.checks, "check");
  unique(project.profiles, "profile");
  unique(project.sinks || [], "sink");
  for (const context of project.context) repoPath(root, context, true);
  for (const check of project.checks) {
    const cwd = repoPath(root, check.cwd || ".", true);
    if (!fs.statSync(cwd).isDirectory()) throw new Error(`Check ${check.id} cwd is not a directory`);
    if (check.timeout_ms > MAX_BUDGET || check.argv.some((item) => item.includes("\0"))) throw new Error(`Invalid check ${check.id}`);
  }
  for (const profile of project.profiles) {
    if (new Set(profile.checks).size !== profile.checks.length) throw new Error(`Duplicate checks in profile ${profile.id}`);
    if (profile.checks.some((id) => !project.checks.some((check) => check.id === id))) throw new Error(`Unknown check in profile ${profile.id}`);
    if (profile.budget_ms !== undefined && profile.budget_ms > MAX_BUDGET) throw new Error("Profile budget exceeds one hour");
  }
  for (const sink of project.sinks || []) {
    if (!sink.argv[0] || sink.timeout_ms > 5000 || sink.argv.some((item) => item.includes("\0"))) throw new Error("Sink executable must be nonempty, timeout at most five seconds, and argv free of NUL");
  }
  return { ...document, project };
}

function redact(text) {
  return text
    .replace(/\b(Bearer\s+)[^\s"']+/gi, "$1[REDACTED]")
    .replace(/\b((?:api[_-]?key|token|secret|password)\s*[:=]\s*)[^\s,;]+/gi, "$1[REDACTED]")
    .replace(/\b(?:sb_secret_|sk-|github_pat_|ghp_)[A-Za-z0-9_-]{8,}/g, "[REDACTED]")
    .replace(/(https?:\/\/)[^\s/@]+:[^\s/@]+@/gi, "$1[REDACTED]@");
}

function stopTree(child) {
  if (!child.pid) return;
  if (process.platform === "win32") {
    const killer = spawn("taskkill.exe", ["/PID", String(child.pid), "/T", "/F"], { stdio: "ignore", windowsHide: true });
    killer.on("error", () => child.kill("SIGKILL"));
    killer.unref();
  } else {
    try { process.kill(-child.pid, "SIGKILL"); }
    catch { child.kill("SIGKILL"); }
  }
}

function runCommand(check, root, timeout, { capture = false, quiet = false, registerAbort = () => {} } = {}) {
  return new Promise((resolve) => {
    const started = Date.now();
    let timedOut = false;
    let interrupted = false;
    let error;
    let done = false;
    let fallback;
    const counts = { stdout: 0, stderr: 0 };
    const chunks = { stdout: [], stderr: [] };
    const captured = { stdout: 0, stderr: 0 };
    const child = spawn(check.argv[0], check.argv.slice(1), {
      cwd: repoPath(root, check.cwd || ".", true),
      stdio: ["ignore", "pipe", "pipe"],
      shell: false,
      detached: process.platform !== "win32",
      windowsHide: true,
    });
    const finish = (code, signal) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      clearTimeout(fallback);
      registerAbort(null);
      const result = {
        id: check.id,
        status: timedOut ? "timed_out" : error ? "environment_unavailable" : code === 0 && !interrupted ? "passed" : "failed",
        exit_code: code,
        signal,
        duration_ms: Date.now() - started,
        stdout_bytes: counts.stdout,
        stderr_bytes: counts.stderr,
      };
      if (error) result.reason = `spawn_error:${error.code || "unknown"}`;
      else if (timedOut) result.reason = "timeout";
      else if (interrupted) result.reason = "interrupted";
      if (capture) {
        for (const stream of ["stdout", "stderr"]) {
          if (chunks[stream].length) result[stream] = redact(Buffer.concat(chunks[stream]).toString("utf8")) + (counts[stream] > OUTPUT_LIMIT ? "\n[truncated]" : "");
        }
      }
      resolve(result);
    };
    const terminate = () => {
      stopTree(child);
      fallback = setTimeout(() => {
        child.stdout.destroy();
        child.stderr.destroy();
        child.unref();
        finish(null, "SIGKILL");
      }, 2000);
    };
    const timer = setTimeout(() => { timedOut = true; terminate(); }, timeout);
    registerAbort(() => { interrupted = true; terminate(); });
    for (const stream of ["stdout", "stderr"]) {
      child[stream].on("data", (chunk) => {
        const previous = counts[stream];
        counts[stream] += chunk.length;
        if (!quiet && previous < 32768) process.stderr.write(chunk.subarray(0, 32768 - previous));
        if (capture && captured[stream] < OUTPUT_LIMIT) {
          const part = chunk.subarray(0, OUTPUT_LIMIT - captured[stream]);
          chunks[stream].push(part);
          captured[stream] += part.length;
        }
      });
    }
    child.on("error", (value) => { error = value; });
    child.on("close", finish);
  });
}

async function notify(project, root, values) {
  const warnings = [];
  for (const sink of project.sinks || []) {
    try {
      const argv = sink.argv.map((argument) => argument.replace(/\{([a-z_]+)\}/g, (_, key) => {
        if (!Object.hasOwn(values, key)) throw new Error(`Unknown sink placeholder: ${key}`);
        return values[key];
      }));
      const result = await runCommand({ ...sink, argv, cwd: "." }, root, sink.timeout_ms, { quiet: true });
      if (result.status !== "passed") warnings.push(`${sink.id}:${result.status}`);
    } catch { warnings.push(`${sink.id}:observer_error`); }
  }
  return warnings;
}

function taskFile(root, task, filename) {
  return managedPath(root, ["tasks", safeId(task), filename]);
}

function loadContract(root, task) {
  const document = readJson(taskFile(root, task, "contract.json"));
  validateRecord("contract", document.value);
  if (document.value.id !== task) throw new Error("Contract task ID does not match its directory");
  return document;
}

function freshness(root, projectDocument, contractDocument, evidence) {
  const invalidated = [];
  if (snapshot(root).fingerprint !== evidence.final_snapshot.fingerprint) invalidated.push("worktree");
  if (evidence.snapshot.fingerprint !== evidence.final_snapshot.fingerprint) invalidated.push("changed_during_validation");
  if (projectDocument.digest !== evidence.config_digest) invalidated.push("project_config");
  if (contractDocument.digest !== evidence.contract_digest) invalidated.push("task_contract");
  if (runnerDigest() !== evidence.runner_digest) invalidated.push("runner");
  return invalidated;
}

function report(root, projectDocument, contractDocument, evidence, file) {
  const invalidated = freshness(root, projectDocument, contractDocument, evidence);
  return {
    task_id: evidence.task_id,
    status: invalidated.length ? "stale" : evidence.status,
    recorded_status: evidence.status,
    fresh: !invalidated.length,
    invalidated_by: invalidated,
    checks_passed: evidence.status === "passed" && !invalidated.length,
    review_required: evidence.review_required,
    required_observations: evidence.required_observations,
    approval: evidence.approval,
    evidence_path: path.relative(root, file).replaceAll("\\", "/"),
  };
}

async function verify(root, document, args) {
  const task = safeId(required(args, "task"));
  const contractDocument = loadContract(root, task);
  const contract = contractDocument.value;
  if (contract.project_id !== document.project.id) throw new Error("Contract belongs to a different project");
  for (const check of contract.checks) repoPath(root, check.cwd, true);
  if (contract.budget_ms > MAX_BUDGET) throw new Error("Contract budget exceeds one hour");
  const lock = managedPath(root, ["tasks", task, "verify.lock"]);
  let lockFd;
  try { lockFd = fs.openSync(lock, "wx", 0o600); }
  catch (error) {
    if (error.code === "EEXIST") throw new Error("Task verification is already locked; inspect a stale lock before removing it");
    throw error;
  }
  fs.closeSync(lockFd);
  let abort;
  let interrupted = false;
  const onSignal = () => { interrupted = true; abort?.(); };
  process.on("SIGINT", onSignal);
  process.on("SIGTERM", onSignal);
  try {
    const started = new Date().toISOString();
    const initial = snapshot(root);
    const executableDigest = runnerDigest();
    const id = `e-${randomUUID()}`;
    const warnings = [];
    const sinkValues = { task_id: task, project_id: document.project.id, profile: contract.profile, evidence_id: id, status: "running" };
    if (args.notify) warnings.push(...await notify(document.project, root, sinkValues));
    const deadline = Date.now() + contract.budget_ms;
    const checks = [];
    let blocked = document.digest !== contract.config_digest ? "project_configuration_changed" : null;
    for (const check of contract.checks) {
      const remaining = deadline - Date.now();
      if (blocked || interrupted || remaining <= 0) {
        checks.push({ id: check.id, status: "not_run", exit_code: null, signal: null, duration_ms: 0, stdout_bytes: 0, stderr_bytes: 0, reason: blocked || (interrupted ? "interrupted" : "budget_exhausted") });
        continue;
      }
      const result = await runCommand(check, root, Math.min(check.timeout_ms, remaining), {
        capture: Boolean(args["capture-output"]), registerAbort: (value) => { abort = value; },
      });
      checks.push(result);
      if (result.status !== "passed") blocked = "previous_check_did_not_pass";
    }
    const final = snapshot(root);
    const firstFailure = checks.find((check) => check.status !== "passed");
    const evidence = {
      version: 1, id, task_id: task, project_id: document.project.id, profile: contract.profile,
      created_at: started, finished_at: new Date().toISOString(),
      status: firstFailure?.status || "passed",
      snapshot: initial, final_snapshot: final,
      config_digest: document.digest, contract_digest: contractDocument.digest, runner_digest: executableDigest,
      checks, required_observations: contract.required_observations,
      review_required: contract.approval_policy.require_review || contract.required_observations.length > 0,
      approval: "not_granted",
    };
    if (firstFailure) evidence.reason = firstFailure.reason || "check_failed";
    if (initial.fingerprint !== final.fingerprint) {
      evidence.status = "failed";
      evidence.reason = "worktree_changed_during_validation";
    }
    validateRecord("evidence", evidence);
    const file = taskFile(root, task, `${id}.json`);
    writeJson(file, evidence, true);
    writeJson(taskFile(root, task, "latest.json"), evidence);
    if (args.notify) warnings.push(...await notify(document.project, root, { ...sinkValues, status: evidence.status === "passed" ? "succeeded" : "failed" }));
    const currentProject = loadProject(root);
    const currentContract = loadContract(root, task);
    return { ...report(root, currentProject, currentContract, evidence, file), observer_warnings: warnings };
  } finally {
    process.off("SIGINT", onSignal);
    process.off("SIGTERM", onSignal);
    fs.unlinkSync(lock);
  }
}

async function main() {
  if (Number(process.versions.node.split(".")[0]) < 22) throw new Error("Iteration requires Node.js 22 or newer");
  const args = parseArgs(process.argv.slice(2));
  if (args.help) {
    console.log("iteration (Node >=22, Git)\n  --root REPO validate\n  --root REPO contract --task ID --goal TEXT --profile ID --scope PATH [--scope PATH]\n  --root REPO verify --task ID [--capture-output] [--notify]\n  --root REPO status --task ID\n  --root REPO record --kind incident|proposal --file JSON\n  validate-record --kind contract|evidence|incident|proposal --file JSON");
    return;
  }
  if (args.command === "validate-record") {
    const kind = required(args, "kind");
    validateRecord(kind, readJson(path.resolve(required(args, "file"))).value);
    console.log(JSON.stringify({ ok: true, kind }));
    return;
  }
  const root = realpath(path.resolve(args.root));
  const document = loadProject(root);
  const project = document.project;
  let result;
  if (args.command === "validate") {
    snapshot(root);
    result = { ok: true, project_id: project.id, profiles: project.profiles.map((profile) => profile.id), checks: project.checks.map((check) => check.id) };
  } else if (args.command === "contract") {
    const task = safeId(required(args, "task"));
    const profile = project.profiles.find((item) => item.id === required(args, "profile"));
    if (!profile) throw new Error("Unknown verification profile");
    if (!args.scope.length) throw new Error("At least one --scope is required");
    args.scope.forEach((item) => repoPath(root, item));
    const checks = profile.checks.map((id) => ({ ...project.checks.find((check) => check.id === id), cwd: project.checks.find((check) => check.id === id).cwd || "." }));
    const contract = {
      version: 1, id: task, project_id: project.id, goal: required(args, "goal"), scope: args.scope,
      profile: profile.id, checks, required_observations: profile.required_observations || [],
      approval_policy: project.approval_policy || { protected_paths: [], require_review: true },
      budget_ms: profile.budget_ms || Math.min(MAX_BUDGET, checks.reduce((sum, check) => sum + check.timeout_ms, 0)),
      config_digest: document.digest, baseline: snapshot(root), created_at: new Date().toISOString(),
    };
    validateRecord("contract", contract);
    const file = taskFile(root, task, "contract.json");
    writeJson(file, contract, true);
    result = { ok: true, task_id: task, contract_path: path.relative(root, file), profile: profile.id, approval: "not_granted" };
  } else if (args.command === "verify") {
    result = await verify(root, document, args);
    process.exitCode = result.checks_passed ? 0 : 1;
  } else if (args.command === "status") {
    const task = safeId(required(args, "task"));
    const contract = loadContract(root, task);
    const file = taskFile(root, task, "latest.json");
    const evidence = readJson(file).value;
    validateRecord("evidence", evidence);
    if (evidence.task_id !== task || evidence.project_id !== project.id) throw new Error("Evidence belongs to a different task or project");
    result = report(root, document, contract, evidence, file);
    process.exitCode = result.checks_passed ? 0 : 1;
  } else if (args.command === "record") {
    const kind = required(args, "kind");
    if (!["incident", "proposal"].includes(kind)) throw new Error("Only incidents and candidate proposals can be recorded");
    const value = readJson(path.resolve(required(args, "file"))).value;
    validateRecord(kind, value);
    safeId(value.id);
    if (kind === "incident") {
      loadContract(root, safeId(value.task_id));
      for (const id of value.evidence_ids) {
        const evidence = readJson(taskFile(root, value.task_id, `${safeId(id)}.json`)).value;
        validateRecord("evidence", evidence);
        if (evidence.id !== id || evidence.task_id !== value.task_id || evidence.project_id !== project.id) throw new Error("Incident evidence reference does not match");
      }
    } else {
      value.scope.forEach((item) => repoPath(root, item));
      if (value.status !== "candidate") throw new Error("The runner cannot activate, approve or retire proposals; use an independently reviewed repository change");
      for (const id of value.incident_ids) {
        const incident = readJson(managedPath(root, ["incidents", `${safeId(id)}.json`])).value;
        validateRecord("incident", incident);
        if (incident.id !== id) throw new Error("Proposal incident reference does not match");
      }
    }
    value.created_at ||= new Date().toISOString();
    const file = managedPath(root, [kind === "incident" ? "incidents" : "proposals", `${value.id}.json`]);
    writeJson(file, value, true);
    result = { ok: true, kind, id: value.id, record_path: path.relative(root, file) };
  }
  console.log(JSON.stringify(result, null, 2));
}

main().catch((error) => {
  console.log(JSON.stringify({ ok: false, error: error.message }));
  process.exitCode = 2;
});
