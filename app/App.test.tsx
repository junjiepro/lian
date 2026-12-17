import { expect, open, test, type OpenOptions } from "nsh/test";
import type { ExploreSpaceEntry, SpaceRecord, TaskItem } from "./src/store/types";

function localProofTask(overrides: Partial<TaskItem> = {}): TaskItem {
  return { id: "onboarding:sample-proof", node_id: "local", source_id: "onboarding.sample", kind: "custom", title: "Sample receipt",
    status: "succeeded", severity: "info", tags: [], badge: "Done", summary: "Persisted proof", metrics: [], actions: [], payload: {}, updated_at: 1,
    artifacts: [{ id: "onboarding:sample-proof:report", task_id: "onboarding:sample-proof", kind: "report_md", title: "Sample receipt",
      summary: "Persisted proof", preview: { markdown: "## Receipt report\n\n- Persisted by daemon\n- No command executed" }, created_at: 1 }], ...overrides };
}

async function openLocalTruth(network: OpenOptions["network"] = {}, options: Partial<OpenOptions> = {}) {
  return open("./App.tsx", { platform: "web", locale: "en-US", width: 1120, height: 740, reducedMotion: true,
    modules: { nsh: { "UrlScheme.url": `${LOCAL_WEB_ORIGIN}/` } }, ...options,
    network: {
      [`GET ${LOCAL_WEB_ORIGIN}/api/lian-config.json*`]: { body: { mode: "local", daemon_http_url: LOCAL_WEB_ORIGIN } },
      [`GET ${LOCAL_WEB_ORIGIN}/v1/tasks`]: { body: [] },
      [`GET ${LOCAL_WEB_ORIGIN}/v1/onboarding/detect*`]: { body: { completed: true, tools: [] } },
      ...(typeof network === "object" ? network : {}),
    } });
}

const SUPABASE_BASE = "https://example.supabase.co";
const CLOUD_WEB_ORIGIN = "https://lian.example.com";
const LOCAL_WEB_ORIGIN = "http://127.0.0.1:47291";

function makeSupabaseStub() {
  return {
    [`POST ${SUPABASE_BASE}/auth/v1/token*`]: {
      status: 200,
      body: {
        access_token: "demo-access",
        refresh_token: "demo-refresh",
        expires_in: 3600,
        user: { id: "user-123", email: "dev@lian.app" },
      },
    },
    [`GET ${SUPABASE_BASE}/rest/v1/lian_nodes*`]: {
      status: 200,
      body: [
        {
          user_id: "user-123",
          node_id: "node-gpu-1",
          hostname: "gpu-workstation",
          os: "linux",
          arch: "x86_64",
          version: "0.1.0",
          online: true,
          permission: "action",
          last_seen_at: new Date().toISOString(),
        },
      ],
    },
    [`GET ${SUPABASE_BASE}/rest/v1/lian_boards*`]: {
      status: 200,
      body: [],
    },
    [`GET ${SUPABASE_BASE}/rest/v1/lian_task_snapshots*`]: {
      status: 200,
      body: [
        {
          user_id: "user-123",
          node_id: "node-gpu-1",
          task_id: "claude-code:sess-42",
          source_id: "claude-code",
          kind: "agent.session",
          title: "lian (main)",
          status: "waiting_input",
          severity: "attention",
          badge: "Waiting",
          summary: "Approve running cargo build?",
          tags: ["claude-code"],
          metrics_json: [{ label: "Tool", value: "Bash" }],
          actions_json: [{ id: "rerun", label: "Rerun", kind: "rerun", danger: false }],
          updated_at: new Date().toISOString(),
        },
      ],
    },
    [`POST ${SUPABASE_BASE}/rest/v1/lian_push_devices*`]: {
      status: 201,
      body: "",
    },
  };
}

async function openContactLightbox(width: number, height: number, network: OpenOptions["network"] = {}, phone = false) {
  const now = new Date().toISOString();
  const task = (id: string, title: string, status: string) => ({
    user_id: "user-123", node_id: "node-gpu-1", task_id: id, title, status,
    source_id: "claude-code", kind: "agent.session", severity: "info", badge: status,
    summary: "", tags: [], metrics_json: [], actions_json: [], updated_at: now,
  });
  const app = await open("./App.tsx", {
    platform: "web", locale: "en-US", width, height, reducedMotion: true,
    modules: { nsh: { "UrlScheme.url": `${CLOUD_WEB_ORIGIN}/`, ...(phone ? { "platform.idiom": "phone" } : {}) } },
    network: {
      [`GET ${CLOUD_WEB_ORIGIN}/api/lian-config.json*`]: {
        body: { mode: "cloud", supabase_url: SUPABASE_BASE, supabase_anon_key: "sb_publishable_fixture", app_version: "0.1.0" },
      },
      ...makeSupabaseStub(),
      [`GET ${SUPABASE_BASE}/rest/v1/lian_task_snapshots*`]: { body: [
        { ...task("approval", "Migration review", "waiting_input"), decision_json: {
          id: "migration-approval", question: "Approve production migration?", evidence: "Dry run passed: 0 destructive changes.",
          options: [{ id: "approve", label: "Approve migration", primary: true }, { id: "reject", label: "Reject" }], created_at: Date.now(),
        } },
        { ...task("delivery", "Contact gallery delivery", "succeeded"), artifacts_json: [
          { id: "proof-a", task_id: "delivery", kind: "report_md", title: "Migration report", summary: "All checks passed.", preview: { md_excerpt: "Validated 12 tables." }, created_at: Date.now() },
          { id: "proof-b", task_id: "delivery", kind: "diff_summary", title: "Schema diff", summary: "Two additive changes.", preview: { insertions: 12, deletions: 0, files_changed: 2 }, created_at: Date.now() - 1 },
        ], telemetry_json: { model: "fixture-model", context_used_tokens: 18000, context_max_tokens: 128000, git_branch: "migration-review" } },
        task("healthy-a", "Healthy runner alpha", "running"),
        task("healthy-b", "Healthy runner beta", "running"),
      ] },
      ...(typeof network === "object" ? network : {}),
    },
  });
  await app.waitFor("Sign In to Lian Cloud");
  await app.type("you@example.com", "dev@lian.app");
  await app.type("At least 6 characters", "secret123");
  await app.press("Sign In to Lian Cloud");
  await app.waitFor("Approve production migration?");
  return app;
}

test("Desktop target boots local-first, opens GitHub and drawers, and switches locale live", async () => {
  const app = await open("./App.tsx", {
    platform: "linux",
    locale: "en-US",
    width: 1200,
    height: 760,
  });
  expect(app.texts()).toContain("Lian 涟");
  expect(app.accessibility("label:GitHub")).toMatchObject({ role: "link", label: "GitHub" });
  await app.press("label:GitHub");
  expect(app.openedUrls()).toEqual(["https://github.com/junjiepro/lian"]);
  await app.press("Sources");
  expect(app.texts()).toContain("Sources & Plugins");
  await app.press("Cloud");
  expect(app.texts()).toContain("Supabase Cloud");

  // M6.1: Live i18n language switching via Select (English -> Simplified Chinese)
  await app.press("label:Language");
  await app.press("简体中文");
  await app.waitFor("数据源");
  expect(app.texts()).toContain("云同步");
});

test("Desktop relaunch restores Dashboard with a HUD or no open windows", async () => {
  const app = await open("./App.tsx", {
    platform: "linux",
    locale: "en-US",
    width: 1200,
    height: 760,
  });
  await app.press("Float HUD");
  expect(app.windowIds()).toContain("hud");
  await app.window("main").pressClose();
  expect(app.windowIds()).not.toContain("main");
  expect(app.quit()).toBe(false);
  await app.reopen();
  expect(app.windowIds()).toContain("main");
  expect(app.windowIds()).toContain("hud");
  await app.window("hud").pressClose();
  await app.window("main").pressClose();
  expect(app.windowIds()).toEqual([]);
  expect(app.quit()).toBe(false);
  await app.reopen();
  expect(app.windowIds()).toEqual(["main"]);
});

test("Terminal dashboard owns cell navigation, live filter, numbered Spaces, help, and Ctrl+K", async () => {
  const spaces = Array.from({ length: 7 }, (_, index) => ({ ...reviewSpace,
    manifest: { ...reviewSpace.manifest, id: `term-${index}`, name: `Term ${index + 1}` } }));
  const app = await open("./App.tsx", {
    platform: "linux", locale: "en-US", width: 640, height: 384,
    modules: { nsh: { "platform.idiom": "terminal" } },
    network: { "GET */v1/spaces*": { body: spaces } },
  });
  await app.waitFor("id:terminal-dashboard");
  await app.waitUntil(() => app.texts().join(" ").includes("Term 1"));
  const keys = app.texts().find((text) => text.includes("Ctrl+C")) ?? "";
  for (const key of ["j/k", "Enter", "Space", "f", "h", "/", "1–9", "?", "Ctrl+K", "r", "Esc", "q", "Ctrl+C"]) expect(keys).toContain(key);
  expect(app.shows("id:terminal-preview")).toBe(false);
  expect(app.texts()).not.toContain("Float HUD");
  expect(app.texts()).not.toContain("Sign In to Lian Cloud");
  expect(app.requests().some((request) => request.url.includes("onboarding"))).toBe(false);
  const inboxStyle = app.spanStyle("id:terminal-nav-inbox");
  for (const key of ["j", "k", "down", "up"]) await app.keyboard.press(key);
  await app.keyboard.press("2");
  expect(app.spanStyle("id:terminal-nav-inbox")).not.toEqual(inboxStyle);
  await app.keyboard.press("1");
  expect(app.spanStyle("id:terminal-nav-inbox")).toEqual(inboxStyle);
  for (let number = 3; number <= 9; number += 1) {
    await app.keyboard.press(String(number));
    expect(app.texts().join(" ")).toContain(`[${number}] Term ${number - 2}`);
  }
  await app.keyboard.press("/");
  await app.type("label:Filter tasks", "absent");
  await app.waitFor("No matching tasks. Esc clears the filter.");
  await app.keyboard.press("enter");
  await app.keyboard.press("2"); // Submitting a filter must release navigation keys.
  await app.keyboard.press("ctrl+k");
  await app.waitFor("id:command-palette");
  await app.type("label:Search artifacts, Spaces, and actions", "Term 1");
  await app.keyboard.press("enter");
  expect(app.shows("id:command-palette")).toBe(false);
  await app.keyboard.press("escape");
  expect(app.shows("id:terminal-filter")).toBe(false);
  await app.keyboard.press("shift+/");
  await app.waitFor("id:terminal-help");
  expect(app.texts()).toContain("1 Inbox · 2 Delivered · 3–9 Spaces / Boards");
  await app.keyboard.press("escape");
  expect(app.shows("id:terminal-help")).toBe(false);
  await app.setViewport(960, 576);
  expect(app.shows("id:terminal-preview")).toBe(true);
  await app.keyboard.press("q");
  expect(app.quit()).toBe(true);
});

test("Fresh local daemon detection opens Smart Setup, wires selected hooks, and permits explicit reentry", async () => {
  const tools = [
    ["claude-code", "Claude Code"], ["codex", "Codex"], ["opencode", "OpenCode"], ["gemini", "Gemini"],
    ["cursor", "Cursor"], ["aider", "Aider"], ["orca", "Orca"], ["docker", "Docker"], ["git", "Git"],
  ].map(([id, name]) => ({ id, name, detected: id !== "aider", hooks_configured: id === "codex", can_configure_hooks: id === "claude-code" || id === "codex" }));
  let emissions = 0;
  const app = await openLocalTruth({
    [`GET ${LOCAL_WEB_ORIGIN}/v1/onboarding/detect*`]: () => ({ body: { completed: false, tools } }),
    [`POST ${LOCAL_WEB_ORIGIN}/v1/onboarding/apply`]: (request) => {
      const body = JSON.parse(request.body ?? "{}");
      for (const tool of tools) if (body.configure_hooks.includes(tool.id)) tool.hooks_configured = true;
      return { body: { ok: true, completed: true, configured: body.configure_hooks, errors: [] } };
    },
    [`POST ${LOCAL_WEB_ORIGIN}/v1/tasks/emit`]: (request) => {
      const body = JSON.parse(request.body ?? "{}");
      expect(body.id).toBe("onboarding:sample-proof");
      expect(body.artifacts[0].kind).toBe("report_md");
      return { body: localProofTask({ updated_at: ++emissions }) };
    },
    [`GET ${LOCAL_WEB_ORIGIN}/v1/tasks/onboarding%3Asample-proof/raw`]: () => ({ body: { id: "onboarding:sample-proof", raw: `raw revision ${emissions}`, payload: {} } }),
  });
  await app.waitFor("id:onboarding-wizard");
  for (const tool of tools) expect(app.shows(`id:onboarding-tool-${tool.id}`)).toBe(true);
  for (const state of ["Detected", "Not found", "1. Configured · Received / verified", "2. Receiving Events · Not yet verified", "3. First Proof Received · Not yet verified"]) expect(app.texts()).toContain(state);
  expect(app.accessibility("id:onboarding-tool-claude-code >> role:checkbox")?.checked).toBe("true");
  expect(app.enabled("id:onboarding-tool-codex >> role:checkbox")).toBe(true);
  await app.keyboard.press("mod+k");
  expect(app.shows("id:command-palette")).toBe(false);
  await app.press("Configure Hooks");
  await app.waitFor("Hooks configured · waiting for events and proof");
  expect(app.shows("id:onboarding-wizard")).toBe(true);
  expect(app.texts()).toContain("2. Receiving Events · Not yet verified");
  await app.press("id:onboarding-tool-codex >> label:Repair / Reconfigure");
  await app.waitUntil(() => app.requests().filter((request) => request.url.endsWith("/onboarding/apply")).length === 2);
  expect(JSON.parse(app.requests().filter((request) => request.url.endsWith("/onboarding/apply"))[1].body ?? "{}").configure_hooks).toEqual(["codex"]);
  await app.press("Emit Sample Proof");
  await app.waitFor("id:artifact-onboarding:sample-proof:report");
  expect(app.texts()).toContain("Sample event and first proof received by the daemon. Tool hook stages above remain independent.");
  expect(app.texts()).toContain("2. Receiving Events · Not yet verified");
  await app.press("id:onboarding-wizard >> label:Continue");
  await app.waitUntil(() => !app.shows("id:onboarding-wizard"));
  expect(app.storage()["lian:onboarding_v2_done"] ).toBe("true");
  await app.hover("label:Settings");
  await app.waitUntil(() => !app.texts().includes("Setup closed. Receiving events and proof are verified independently."), { timeout: 8000 });
  await app.press("id:artifact-onboarding:sample-proof:report >> label:Inspect");
  await app.press("Process & Telemetry"); await app.press("Load raw output");
  await app.waitFor("raw revision 1");
  await app.press("Settings"); await app.press("Run Smart Setup");
  await app.press("Emit Sample Proof"); await app.press("id:onboarding-wizard >> label:Continue");
  await app.hover("label:Settings");
  await app.waitUntil(() => !app.texts().includes("Setup closed. Receiving events and proof are verified independently."), { timeout: 8000 });
  await app.press("id:artifact-onboarding:sample-proof:report >> label:Inspect");
  await app.press("Process & Telemetry");
  expect(app.texts()).not.toContain("raw revision 1");
  await app.press("Load raw output"); await app.waitFor("raw revision 2");
  expect(app.requests().filter((request) => request.url.endsWith("/raw")).length).toBe(2);
  await app.keyboard.press("escape");
  await app.keyboard.press("mod+k");
  await app.type("label:Search artifacts, Spaces, and actions", "Run Smart Setup");
  await app.keyboard.press("enter");
  await app.waitFor("id:onboarding-wizard");
  await app.press("Skip for now");
  await app.waitUntil(() => !app.shows("id:onboarding-wizard"));
  await app.press("Settings");
  await app.press("Run Smart Setup");
  await app.waitFor("id:onboarding-wizard");
  await app.keyboard.press("escape");
  expect(app.shows("id:onboarding-wizard")).toBe(false);
});

test("HUD requires consent for dangerous primary and expanded options while preserving the blocker", async () => {
  const task = localProofTask({ status: "waiting_input", decision: { id: "hud-question", question: "Erase workspace?", evidence: "Destructive action",
    options: [{ id: "erase", label: "Erase workspace", primary: true, danger: true }, { id: "reject", label: "Keep workspace" }], created_at: 1 } });
  const app = await openLocalTruth({
    "GET */v1/onboarding/detect*": { body: { completed: true, tools: [] } },
    [`POST ${LOCAL_WEB_ORIGIN}/v1/tasks/emit`]: { body: task },
    [`POST ${LOCAL_WEB_ORIGIN}/v1/decisions/hud-question/resolve`]: { body: { ok: true, focused: false, cleared: false, message: "Decision action received" } },
  }, { platform: "linux" });
  await app.press("Settings"); await app.press("Run Smart Setup"); await app.press("Emit Sample Proof");
  await app.waitFor("id:artifact-onboarding:sample-proof:report"); await app.keyboard.press("escape");
  await app.press("Float HUD"); await app.window("main").pressClose();
  await app.waitFor("id:floating-hud");
  const requests = () => app.requests().filter((request) => request.url.endsWith("/hud-question/resolve"));
  app.onDialog(() => "Cancel"); await app.press("id:floating-hud >> label:Erase workspace"); expect(requests().length).toBe(0);
  app.onDialog(() => "Erase workspace"); await app.press("id:floating-hud >> label:Erase workspace");
  await app.waitUntil(() => requests().length === 1);
  expect(app.shows("id:floating-hud >> label:Jump to terminal")).toBe(true);
  expect(app.shows("id:floating-hud >> label:Dismiss alert")).toBe(true);
  await app.press("id:floating-hud >> label:Expand HUD decisions");
  expect(app.shows("id:floating-hud >> label:Keep workspace")).toBe(true);
  app.onDialog(() => "Cancel"); await app.press("id:floating-hud >> label:Erase workspace"); expect(requests().length).toBe(1);
});

test("Local Web unlock exchanges a token after 401, retains consent truth, and reports offline mutations", async () => {
  let unlocked = false;
  const task = localProofTask({ id: "approval", source_id: "claude-code", status: "waiting_input", artifacts: [],
    payload: { _meta: { decision_focused_at: 1 } }, decision: { id: "approval-prompt", question: "Delete production data?", evidence: "Irreversible change",
      created_at: 1, options: [{ id: "focus", label: "Approve", primary: true }, { id: "delete", label: "Delete data", danger: true }, { id: "dismiss", label: "Resolve" }] } });
  const app = await openLocalTruth({
    [`GET ${LOCAL_WEB_ORIGIN}/v1/tasks`]: () => unlocked ? { body: [task] } : { status: 401, body: "Unauthorized" },
    [`POST ${LOCAL_WEB_ORIGIN}/api/bootstrap`]: (request) => { expect(JSON.parse(request.body ?? "{}")).toEqual({ token: "unlock-fixture" }); unlocked = true; return { body: { ok: true } }; },
    [`POST ${LOCAL_WEB_ORIGIN}/v1/decisions/approval-prompt/resolve`]: (request) => ({ body: { ok: true, focused: JSON.parse(request.body ?? "{}").option_id === "focus", cleared: false, message: "Terminal focused; waiting remains" } }),
  });
  await app.waitFor("id:local-web-unlock");
  await app.type("label:Daemon token", "unlock-fixture"); await app.press("label:Unlock Local Web");
  await app.waitFor("id:decision-approval"); expect(app.shows("id:local-web-unlock")).toBe(false);
  expect(Object.values(app.storage())).not.toContain("unlock-fixture");
  expect(app.shows("id:decision-focused-approval")).toBe(true);
  await app.press("id:decision-approval >> label:Jump to terminal");
  await app.waitFor("Terminal focused; waiting remains");
  expect(app.shows("id:decision-approval")).toBe(true);
  const resolves = () => app.requests().filter((request) => request.url.endsWith("/approval-prompt/resolve"));
  expect(JSON.parse(resolves()[0].body ?? "{}").option_id).toBe("focus");
  app.onDialog(() => "Cancel"); await app.press("id:decision-approval >> label:Delete data");
  expect(resolves().length).toBe(1);
  app.onDialog((dialog) => { expect(dialog.message).toContain("real resolution action"); return "Delete data"; });
  await app.press("id:decision-approval >> label:Delete data");
  await app.waitUntil(() => resolves().length === 2);
  await app.press("id:decision-approval >> label:Inspect");
  await app.press("label:Rerun"); await app.waitFor("Action not sent: the daemon is disconnected. Reconnect and try again.");
  expect(app.texts().filter((text) => text === "Action not sent: the daemon is disconnected. Reconnect and try again.").length).toBe(1);
});

test("Local proof comparison renders Markdown and unified diff, and Inspect keeps the clicked proof", async () => {
  const task = localProofTask({ id: "delivery", artifacts: [
    { id: "report", task_id: "delivery", kind: "report_md", title: "Release report", summary: "Checks passed", created_at: 1, preview: { markdown: "## Release evidence\n\n- Verified schema\n- Reviewed report" } },
    { id: "diff", task_id: "delivery", kind: "diff_summary", title: "Schema diff", summary: "Actual patch", created_at: 2,
      preview: { diff: "--- a/schema.sql\n+++ b/schema.sql\n@@ -1 +1 @@\n-old column\n+new column", insertions: 1, deletions: 1 } },
    { id: "image", task_id: "delivery", kind: "screenshot", title: "Screenshot", summary: "Local image", created_at: 3, preview: { path: "C:\\proofs\\capture.png" } },
  ] });
  const app = await openLocalTruth({ [`GET ${LOCAL_WEB_ORIGIN}/v1/tasks`]: { body: [task] } });
  await app.waitFor("Release evidence"); expect(app.texts()).not.toContain("## Release evidence");
  expect(app.spanStyle("text:+new column")).not.toEqual(app.spanStyle("text:-old column"));
  await app.failImages(`${LOCAL_WEB_ORIGIN}/v1/artifacts/file?task_id=delivery&artifact_id=image`);
  await app.waitFor("Preview unavailable. Open the artifact to inspect its output.");
  await app.press("id:artifact-report >> label:Pick >> nth=0"); await app.press("id:artifact-diff >> label:Pick >> nth=0");
  await app.press("label:Compare side by side");
  await app.press("id:compare-artifact-diff >> label:Inspect");
  await app.waitFor("id:artifact-evidence-diff"); expect(app.shows("id:artifact-evidence-report")).toBe(false);
  expect(app.texts().join(" ")).toContain("does not merge Git branches");
});

test("Handoff menu preserves launch diagnostics and truthful receipt copy feedback", async () => {
  const receipt = "## Proof\n\nCredential: [REDACTED:secret]\n";
  const copied: string[] = [];
  const app = await openLocalTruth({ [`GET ${LOCAL_WEB_ORIGIN}/v1/tasks`]: { body: [localProofTask()] },
    [`POST ${LOCAL_WEB_ORIGIN}/v1/context/handoff`]: { body: { ok: false, capsule_id: "packet-1", target: "codex", markdown_path: "/packets/context.md",
      command: ["codex", "--prompt-file", "/packets/context.md"], launched: false, exit_code: 127, output_excerpt: "codex executable not found", message: "Packet saved, launch failed" } },
    [`POST ${LOCAL_WEB_ORIGIN}/v1/receipts`]: { body: { content: receipt, redactions_applied: 2 } },
  }, { modules: { nsh: { "UrlScheme.url": `${LOCAL_WEB_ORIGIN}/`, "Clipboard.writeText": (value: string) => {
    copied.push(value); return copied.length === 1 ? "requested" : "failed";
  } } } });
  const trigger = "id:artifact-onboarding:sample-proof:report >> label:Hand off";
  await app.waitFor("id:artifact-onboarding:sample-proof:report");
  await app.press(trigger); await app.press("Codex");
  await app.waitFor("id:handoff-result");
  const text = app.texts().join(" ");
  for (const detail of ["/packets/context.md", '["codex","--prompt-file","/packets/context.md"]', "launched: false", "exit_code: 127", "codex executable not found"]) expect(text).toContain(detail);
  expect(text).not.toContain("Handed off to Codex");
  await app.press("id:handoff-result >> label:Close"); expect(app.shows("id:handoff-result")).toBe(false);

  const receipts = () => app.requests().filter((request) => request.url.endsWith("/v1/receipts"));
  await app.press(trigger); await app.press("label:Copy redacted receipt");
  await app.waitFor("Redacted receipt copy requested (2 redactions)");
  expect(app.texts()).not.toContain("Redacted receipt copied (2 redactions)");
  expect(receipts().length).toBe(1);
  expect(JSON.parse(receipts()[0].body ?? "{}")).toEqual({ task_id: "onboarding:sample-proof", format: "pr", include_diff: true, anonymize_paths: true });
  expect(copied).toEqual([receipt]); expect(app.enabled(trigger)).toBe(true);
  await app.press(trigger); await app.press("label:Copy redacted receipt");
  await app.waitFor("Error: Clipboard write failed. Retry the copy.");
  expect(receipts().length).toBe(2); expect(copied).toEqual([receipt, receipt]); expect(app.enabled(trigger)).toBe(true);
  expect(app.requests().filter((request) => request.url.endsWith("/v1/context/handoff")).length).toBe(1);
  expect(app.requests().some((request) => request.url.endsWith("/v1/context/distill"))).toBe(false);
});

test("Handoff result owns Escape before Inspector and releases the binding on close", async () => {
  const app = await openLocalTruth({
    [`GET ${LOCAL_WEB_ORIGIN}/v1/tasks`]: { body: [localProofTask()] },
    [`POST ${LOCAL_WEB_ORIGIN}/v1/context/handoff`]: { body: { ok: true, capsule_id: "packet-escape", target: "clipboard",
      markdown_path: "/packets/escape.md", markdown: "Synthetic grounded packet", launched: false, message: "Packet prepared" } },
  }, { width: 720, height: 480, modules: { nsh: { "UrlScheme.url": `${LOCAL_WEB_ORIGIN}/`, "Clipboard.writeText": () => "requested" } } });
  const proof = "id:artifact-onboarding:sample-proof:report";
  const trigger = "id:panel-inspector >> label:Hand off";
  const openResult = async () => {
    await app.press(trigger); await app.press("label:Copy LCP capsule"); await app.waitFor("id:handoff-result");
  };
  await app.waitFor(proof); await app.press(`${proof} >> label:Inspect`);
  await app.waitFor("id:panel-inspector");
  await app.press(trigger); await app.keyboard.press("escape");
  expect(app.shows("id:panel-inspector")).toBe(true);
  await openResult(); await app.keyboard.press("escape");
  expect(app.shows("id:handoff-result")).toBe(false);
  expect(app.shows("id:panel-inspector")).toBe(true);
  expect(app.shows(proof)).toBe(true);
  await app.keyboard.press("escape");
  expect(app.shows("id:panel-inspector")).toBe(false);
  await app.press(`${proof} >> label:Inspect`); await openResult();
  await app.press("id:handoff-result >> label:Close");
  expect(app.shows("id:handoff-result")).toBe(false);
  expect(app.shows("id:panel-inspector")).toBe(true);
  await app.keyboard.press("escape");
  expect(app.shows("id:panel-inspector")).toBe(false);
  expect(app.requests().filter((request) => request.url.endsWith("/v1/context/handoff")).length).toBe(2);
});

test("Local Web mode (mode: local) boots zero-login directly into Dashboard", async () => {
  const app = await open("./App.tsx", {
    platform: "web",
    locale: "en-US",
    width: 1200,
    height: 760,
    modules: {
      nsh: {
        "UrlScheme.url": `${LOCAL_WEB_ORIGIN}/`,
      },
    },
    network: {
      [`GET ${LOCAL_WEB_ORIGIN}/api/lian-config.json*`]: {
        status: 200,
        body: {
          mode: "local",
          daemon_http_url: LOCAL_WEB_ORIGIN,
          daemon_ws_url: "ws://127.0.0.1:47291/v1/ws",
          app_version: "0.1.0",
        },
      },
      [`GET ${LOCAL_WEB_ORIGIN}/v1/snapshot*`]: {
        status: 200,
        body: {
          node: {
            node_id: "local-dev",
            hostname: "dev-box",
            os: "linux",
            arch: "x86_64",
            version: "0.1.0",
            online: true,
            is_local: true,
          },
          nodes: [],
          peers: [],
          plugins: [],
          sources: [],
          boards: [],
          tasks: [],
          cloud: null,
        },
      },
      [`GET ${LOCAL_WEB_ORIGIN}/v1/pair/info*`]: {
        status: 200,
        body: {
          node_id: "local-dev",
          hostname: "dev-box",
          public_key: "ed25519-test",
          pair_code: "123-456",
          listen_addr: "127.0.0.1:47291",
        },
      },
    },
  });
  await app.waitFor("Local Web");
  expect(app.shows("id:onboarding-wizard")).toBe(false); // Unknown/unmocked detection must not auto-open.
  expect(app.texts()).toContain("Sources");
  expect(app.texts()).not.toContain("Sign In to Lian Cloud");
  await app.press("label:GitHub");
  expect(app.openedUrls()).toEqual(["https://github.com/junjiepro/lian"]);
});

test("Cloud Platform Web pre-populates Supabase config, signs in with Email+Password only, and shows new Web version banner", async () => {
  const app = await open("./App.tsx", {
    platform: "web",
    locale: "en-US",
    width: 1200,
    height: 760,
    modules: {
      nsh: {
        "UrlScheme.url": `${CLOUD_WEB_ORIGIN}/`,
      },
    },
    network: {
      [`GET ${CLOUD_WEB_ORIGIN}/api/lian-config.json*`]: {
        status: 200,
        body: {
          mode: "cloud",
          supabase_url: SUPABASE_BASE,
          supabase_anon_key: "sb_publishable_cloud_web",
          app_version: "0.2.0",
        },
      },
      ...makeSupabaseStub(),
    },
  });
  await app.waitFor("Sign In to Lian Cloud");
  // Supabase config is auto-filled and collapsed: only email + password required
  await app.waitFor(`Auto-configured from ${CLOUD_WEB_ORIGIN}`);
  await app.type("you@example.com", "dev@lian.app");
  await app.type("At least 6 characters", "secret123");
  await app.press("Sign In to Lian Cloud");
  await app.waitFor("lian (main)");
  expect(app.texts()).toContain("1 waiting input");
  expect(app.texts()).toContain("@gpu-workstation");
  // Cloud Web newer app_version triggers reload banner
  expect(app.texts()).toContain("New version v0.2.0 deployed");
});

test("Mobile companion target (iOS) signs in and displays action feedback without claiming resolution", async () => {
  const app = await open("./App.tsx", {
    platform: "ios",
    locale: "en-US",
    network: {
      [`GET ${CLOUD_WEB_ORIGIN}/api/lian-config.json*`]: {
        status: 200,
        body: {
          mode: "cloud",
          supabase_url: SUPABASE_BASE,
          supabase_anon_key: "sb_publishable_mobile_discovered",
          app_version: "0.1.0",
        },
      },
      ...makeSupabaseStub(),
      [`GET ${SUPABASE_BASE}/rest/v1/lian_task_snapshots*`]: { body: [{
        user_id: "user-123", node_id: "node-gpu-1", task_id: "mobile", source_id: "claude-code", kind: "agent.session", title: "lian (main)",
        status: "waiting_input", severity: "attention", tags: [], actions_json: [], metrics_json: [], updated_at: new Date().toISOString(),
        decision_json: { id: "mobile-question", question: "Review mobile change?", evidence: "Preview received", created_at: 1,
          options: [{ id: "approve", label: "Approve", primary: true }] },
        artifacts_json: [{ id: "mobile-a", task_id: "mobile", kind: "report_md", title: "First report", summary: "First", created_at: 1, preview: { markdown: "## First evidence" } },
          { id: "mobile-b", task_id: "mobile", kind: "report_md", title: "Second report", summary: "Second", created_at: 2, preview: { markdown: "## Second evidence" } }],
      }] },
      [`POST ${SUPABASE_BASE}/rest/v1/lian_action_requests*`]: { status: 201, body: "" },
    },
  });
  await app.waitFor("Sign In to Lian Cloud");
  await app.type("text:https://lian.example.com", CLOUD_WEB_ORIGIN);
  await app.press("Auto-Discover");
  await app.waitFor(`text:${SUPABASE_BASE}`);
  await app.type("you@example.com", "dev@lian.app");
  await app.type("At least 6 characters", "secret123");
  await app.press("Sign In to Lian Cloud");
  await app.waitFor("lian (main)");
  expect(app.texts()).toContain("Waiting Input");
  await app.press("id:decision-mobile >> label:Approve");
  await app.waitFor("Sent decision_resolve:mobile-question:approve to @gpu-workstation. Waiting for the workstation's execution result.");
  expect(app.shows("id:decision-mobile")).toBe(true);
});

test("Phone Web comparison opens the clicked proof, not its sibling", async () => {
  const app = await openContactLightbox(390, 844, {}, true);
  await app.press("label:Delivered");
  await app.press("id:artifact-proof-a >> label:Pick >> nth=0"); await app.press("id:artifact-proof-b >> label:Pick >> nth=0");
  await app.press("label:Compare side by side");
  await app.press("id:compare-artifact-proof-b >> label:Inspect");
  await app.waitFor("id:artifact-evidence-proof-b"); expect(app.shows("id:artifact-evidence-proof-a")).toBe(false);
});

test("Desktop target surfaces non-blocking nsh/updater banner when a newer release exists", async () => {
  const app = await open("./App.tsx", {
    platform: "linux",
    locale: "en-US",
    width: 1200,
    height: 760,
    modules: {
      "nsh/updater": {
        checkForUpdate: async () => ({
          version: "0.3.0",
          notes: "Faster daemon sync",
          date: "2026-12-09",
          canInstall: true,
        }),
        downloadUpdate: async () => {},
        installAndRestart: async () => {},
        installOnQuit: async () => {},
      },
    },
  });
  await app.waitFor("Update v0.3.0 available");
  expect(app.texts()).toContain("Download");
});

test("Contact Lightbox leads with outcomes, picks two proofs and opens Contact Compare while healthy agents stay collapsed", async () => {
  const app = await openContactLightbox(1120, 740);
  expect(app.texts().indexOf("Blocking decisions")).toBeLessThan(app.texts().indexOf("Delivered today"));
  expect(app.texts()).toContain("Dry run passed: 0 destructive changes.");
  expect(app.texts()).toContain("Migration report");
  expect(app.texts()).toContain("Schema diff");
  expect(app.texts()).not.toContain("Healthy runner alpha");
  expect(app.texts()).not.toContain("Healthy runner beta");
  expect(app.accessibility("label:Show running agents")?.expanded).not.toBe(true);

  await app.press("id:artifact-proof-a >> label:Pick >> nth=0");
  await app.press("id:artifact-proof-b >> label:Pick >> nth=0");
  expect(app.accessibility("id:artifact-proof-a >> label:Pick >> nth=0")).toMatchObject({ role: "checkbox" });
  expect(app.accessibility("id:artifact-proof-b >> label:Pick >> nth=0")).toMatchObject({ role: "checkbox" });
  expect(app.shows("id:artifact-proof-a >> label:Picked")).toBe(true);
  expect(app.shows("id:artifact-proof-b >> label:Picked")).toBe(true);
  expect(app.shows("id:contact-compare-bar")).toBe(true);
  expect(app.texts()).toContain("2 selected");
  expect(app.shows("label:Show running agents")).toBe(true);
  expect(app.accessibility("label:Show running agents")?.expanded).not.toBe(true);
  await app.press("Compare side by side");
  await app.waitFor("id:contact-compare-panel");
  expect(app.texts()).toContain("Contact Compare");
  expect(app.texts()).toContain("Migration report");
  expect(app.texts()).toContain("Schema diff");
  await app.keyboard.press("escape");
  expect(app.shows("id:contact-compare-panel")).toBe(false);
  expect(app.texts()).toContain("2 selected");
});

test("At 720×480 Mod+K filters and navigates commands, Escape dismisses, and Sources Cloud Inspector remain exclusive", async () => {
  const app = await openContactLightbox(720, 480);
  await app.keyboard.press("mod+k");
  await app.waitFor("id:command-palette");
  await app.type("label:Search artifacts, Spaces, and actions", "Plugins");
  await app.keyboard.press("down");
  await app.keyboard.press("up");
  await app.keyboard.press("enter");
  await app.waitFor("id:panel-sources");
  expect(app.shows("id:command-palette")).toBe(false);
  expect(app.shows("id:panel-cloud")).toBe(false);
  expect(app.shows("id:panel-inspector")).toBe(false);

  await app.keyboard.press("mod+k");
  await app.type("label:Search artifacts, Spaces, and actions", "Supabase");
  await app.keyboard.press("enter");
  await app.waitFor("id:panel-cloud");
  expect(app.shows("id:panel-sources")).toBe(false);
  expect(app.shows("id:panel-inspector")).toBe(false);

  await app.keyboard.press("mod+k");
  await app.type("label:Search artifacts, Spaces, and actions", "Approve production");
  await app.keyboard.press("enter");
  await app.waitFor("id:panel-inspector");
  expect(app.shows("id:panel-cloud")).toBe(false);
  expect(app.shows("id:panel-sources")).toBe(false);
  expect(app.shows("id:inspector-telemetry")).toBe(false);
  await app.keyboard.press("escape");
  expect(app.shows("id:panel-inspector")).toBe(false);
  await app.keyboard.press("mod+k");
  await app.keyboard.press("escape");
  expect(app.shows("id:command-palette")).toBe(false);
  await app.press("label:Language");
  await app.press("简体中文");
  await app.waitFor("待处理");
});

const reviewSpace: SpaceRecord = {
  manifest: {
    schema: "lian.space/v1", id: "review-copy", name: "Review copy", tagline: "Review diffs and decisions.",
    version: "1.0.0", icon: "layers", accent: "cobalt", author: "local", category: "coding",
    attention: { mode: "outcome_first", quiet_while_running: true, notify_on: ["artifact", "decision"] },
    permissions: { observe: ["claude-code"], git_read: true, notify: true, network: [], exec: [["cargo", "check"]] },
    sources: [], extractors: [], actions: [], layout: { preset: "artifact_gallery" },
  },
  builtin: false, exec_approved: false, approved_exec: [], pending_exec: [["cargo", "check"]], updated_at: 1,
};
const reviewEntry: ExploreSpaceEntry = {
  id: "review-desk", name: "Review desk", tagline: "Review diffs and decisions.", category: "coding", author: "Lian",
  repo: "builtin:review-desk", sha256: "fixture", permissions_summary: "Observe Claude Code; run cargo check with approval.",
  requires_exec: true, tools: ["claude-code", "codex"], remix_count: 0, tags: ["review", "diff"], builtin: true,
};

async function openLocalWorkspace(network: OpenOptions["network"] = {}, locale = "en-US") {
  const app = await open("./App.tsx", {
    platform: "web", locale, width: 1120, height: 740, reducedMotion: true,
    modules: { nsh: { "UrlScheme.url": `${LOCAL_WEB_ORIGIN}/` } },
    network: {
      [`GET ${LOCAL_WEB_ORIGIN}/api/lian-config.json*`]: { body: { mode: "local", daemon_http_url: LOCAL_WEB_ORIGIN, app_version: "0.1.0" } },
      [`GET ${LOCAL_WEB_ORIGIN}/v1/spaces`]: { body: [] },
      [`GET ${LOCAL_WEB_ORIGIN}/v1/explore/agents`]: { body: ["claude", "codex", "opencode"] },
      ...(typeof network === "object" ? network : {}),
    },
  });
  await app.waitFor("Local Web");
  await app.press("label:Explore Spaces");
  await app.waitFor("id:explore-view");
  return app;
}

test("Local Explore reviews exact exec argv; AI Remix applies the reviewed draft without regeneration", async () => {
  const approved = { ...reviewSpace, exec_approved: true, approved_exec: [["cargo", "check"]], pending_exec: [], updated_at: 2 };
  const aiSpace = { ...approved, manifest: { ...reviewSpace.manifest, id: "review-ai", name: "AI review",
    attention: { ...reviewSpace.manifest.attention, mode: "decisions_only" } }, updated_at: 3 };
  const app = await openLocalWorkspace({
    [`GET ${LOCAL_WEB_ORIGIN}/v1/explore?*`]: { body: [reviewEntry,
      { ...reviewEntry, id: "research-desk", name: "Research desk", category: "research", requires_exec: false }] },
    [`POST ${LOCAL_WEB_ORIGIN}/v1/spaces/remix`]: (request) => ({ body: JSON.parse(request.body ?? "{}").approve_permissions ? approved : reviewSpace }),
    [`POST ${LOCAL_WEB_ORIGIN}/v1/spaces/review-copy/approve`]: { body: approved },
    [`POST ${LOCAL_WEB_ORIGIN}/v1/explore/ai-remix/cancel`]: { body: { ok: true } },
    [`POST ${LOCAL_WEB_ORIGIN}/v1/spaces/review-ai/rollback`]: { body: { ok: true, space: { ...reviewSpace, manifest: aiSpace.manifest, updated_at: 4 } } },
    [`POST ${LOCAL_WEB_ORIGIN}/v1/spaces/review-copy/ai-remix`]: (request) => {
      const committing = JSON.parse(request.body ?? "{}").commit_draft_id === "draft-review";
      return { body: { ok: committing, space: committing ? aiSpace : null, stages: [
        { step: "stage", status: "done" }, { step: "edit", status: "done" }, { step: "validate", status: "done" },
        { step: "permissions", status: committing ? "done" : "awaiting_approval" }, { step: "swap", status: committing ? "done" : "pending" },
      ], validation: { valid: true, errors: [], warnings: [], requested_exec: [["cargo", "check"]], new_exec: [["cargo", "check"]] },
        draft_id: committing ? null : "draft-review", draft_diff: '-mode = "outcome_first"\n+mode = "decisions_only"',
        rollback_available: committing, requires_permission_approval: !committing, pending_exec: committing ? [] : [["cargo", "check"]] } };
    },
  });
  await app.waitFor("id:explore-review-desk");
  await app.press("label:Research");
  await app.waitFor("id:explore-research-desk");
  expect(app.shows("id:explore-review-desk")).toBe(false);
  await app.press("label:Coding");
  await app.waitFor("id:explore-review-desk");
  expect(app.shows("id:explore-research-desk")).toBe(false);
  await app.press("id:explore-review-desk >> label:AI Remix");
  await app.waitFor("id:ai-remix-dialog");
  await app.press("label:Remix agent");
  await app.press("Codex");
  await app.keyboard.press("escape");
  expect(app.shows("id:ai-remix-dialog")).toBe(false);
  expect(app.shows("id:explore-view")).toBe(true);
  await app.type("label:Search Spaces", "missing");
  await app.waitFor("No matching Spaces");
  await app.clear("label:Search Spaces");
  await app.type("label:Search Spaces", "review");
  await app.waitFor("id:explore-review-desk");
  app.onDialog(() => "Cancel");
  await app.press("id:explore-review-desk >> label:Create from template");
  expect(app.requests().filter((request) => request.url.endsWith("/v1/spaces/remix"))).toEqual([]);
  app.onDialog((dialog) => { expect(dialog.buttons).toContain("Remix & Approve exec"); return "Remix read-only"; });
  await app.press("id:explore-review-desk >> label:Create from template");
  await app.waitFor("id:space-header");
  expect(app.texts()).toContain("Requires exec approval");
  expect(JSON.parse(app.requests().find((request) => request.url.endsWith("/v1/spaces/remix"))?.body ?? "{}")).toMatchObject({ source_id: "review-desk", approve_permissions: false });
  app.onDialog((dialog) => { expect(dialog.message).toContain('["cargo","check"]'); return "Approve exec"; });
  await app.press("label:Approve exec");
  await app.waitFor("Exec approved");
  expect(JSON.parse(app.requests().find((request) => request.url.endsWith("/approve"))?.body ?? "{}")).toMatchObject({ exec: [["cargo", "check"]], approve_all: false });
  await app.press("label:AI Remix");
  await app.waitFor("id:ai-remix-dialog");
  await app.type("label:Remix prompt", "Observe migration checks");
  await app.press("label:Remix agent");
  await app.press("Codex");
  await app.press("label:Run AI Remix");
  await app.waitFor("Draft ready for review");
  expect(app.shows("id:ai-remix-dialog")).toBe(true);
  expect(app.texts()).toContain('-mode = "outcome_first"\n+mode = "decisions_only"');
  expect(app.texts().join(" ")).toContain('["cargo","check"]');
  expect(app.texts()).toContain("Awaiting approval");
  await app.press("label:Approve exec & Apply");
  await app.waitFor("AI review");
  expect(app.shows("id:ai-remix-dialog")).toBe(false);
  const phases = app.requests().filter((request) => request.url.endsWith("/ai-remix")).map((request) => JSON.parse(request.body ?? "{}"));
  expect(phases[0]).toMatchObject({ prompt: "Observe migration checks", agent: "codex", approve_new_permissions: false, preview_only: true });
  expect(typeof phases[0].job_id).toBe("string");
  expect(phases[1]).toEqual({ prompt: "Observe migration checks", commit_draft_id: "draft-review", approve_new_permissions: true, approved_exec: [["cargo", "check"]] });
  expect(phases.length).toBe(2);
  await app.press("label:Rollback last remix");
  await app.waitFor("Restored previous Space revision");
  expect(app.requests().filter((request) => request.url.endsWith("/rollback")).length).toBe(1);
  await app.press("label:Explore Spaces");
  await app.waitFor("id:explore-review-desk");
  app.onDialog((dialog) => dialog.buttons.includes("Approve exec") ? "Approve exec" : "Remix & Approve exec");
  await app.press("id:explore-review-desk >> label:Create from template");
  await app.waitFor("id:space-header");
  const remixes = app.requests().filter((request) => request.url.endsWith("/v1/spaces/remix"));
  expect(JSON.parse(remixes[1].body ?? "{}").approve_permissions).toBe(false);
  const grants = app.requests().filter((request) => request.url.endsWith("/approve"));
  expect(grants.length).toBe(2);
  expect(JSON.parse(grants[1].body ?? "{}")).toMatchObject({ exec: [["cargo", "check"]], approve_all: false });
});

test("Local Explore localizes catalog search, gates remote packages, and keeps template cloning available without AI CLIs", async () => {
  const starter = { ...reviewEntry, id: "pr-review-studio", installed: true, requires_exec: false };
  const remote = { ...reviewEntry, id: "remote-desk", builtin: false, installed: false };
  const app = await openLocalWorkspace({
    [`GET ${LOCAL_WEB_ORIGIN}/v1/explore?*`]: { body: [starter, remote] },
    [`GET ${LOCAL_WEB_ORIGIN}/v1/explore/agents`]: { body: [] },
    [`POST ${LOCAL_WEB_ORIGIN}/v1/spaces/remix`]: { body: reviewSpace },
  });
  await app.waitFor("id:explore-remote-desk");
  expect(app.enabled("id:explore-remote-desk >> label:Create from template")).toBe(false);
  expect(app.enabled("id:explore-remote-desk >> label:AI Remix")).toBe(false);
  expect(app.texts()).toContain("Catalog entry only — source package is not installed locally yet.");
  await app.press("label:Language"); await app.press("简体中文");
  await app.type("label:搜索工作空间", "审查");
  await app.waitFor("id:explore-pr-review-studio");
  expect(app.shows("id:explore-remote-desk")).toBe(false);
  expect(app.texts().join(" ")).not.toContain("zh-CN.explore.catalog");
  expect(app.requests().filter((request) => request.url.includes("/v1/explore?")).every((request) => !request.url.includes("q="))).toBe(true);
  await app.press("id:explore-pr-review-studio >> label:AI 改写");
  await app.waitFor("id:ai-remix-dialog");
  expect(app.texts().join(" ")).toContain("claude");
  expect(app.enabled("label:运行 AI 改写")).toBe(false);
  await app.press("id:ai-remix-dialog >> label:从模板创建");
  await app.waitFor("id:space-header");
  expect(app.requests().filter((request) => request.url.endsWith("/ai-remix")).length).toBe(0);
});

test("AI preview clones starters and Escape cancels the backend job and ignores its late draft", async () => {
  const app = await openLocalWorkspace({
    [`GET ${LOCAL_WEB_ORIGIN}/v1/explore?*`]: { body: [reviewEntry] },
    [`POST ${LOCAL_WEB_ORIGIN}/v1/explore/ai-remix/cancel`]: { body: { ok: true } },
    [`POST ${LOCAL_WEB_ORIGIN}/v1/spaces/review-desk/ai-remix`]: { delay: 150, body: {
      ok: true, draft_id: "late-draft", draft_diff: "Late draft must stay hidden", stages: [], pending_exec: [],
      requires_permission_approval: false, validation: { valid: true, errors: [], warnings: [], requested_exec: [], new_exec: [] },
    } },
  });
  await app.waitFor("id:explore-review-desk");
  await app.press("id:explore-review-desk >> label:AI Remix");
  await app.waitFor("Detected CLIs: Claude Code, Codex, OpenCode");
  expect(app.texts()).toContain("AI Remix creates a new Space copy by default so the starter template stays untouched.");
  await app.type("label:Remix prompt", "Collect review evidence");
  await app.press("label:Run AI Remix");
  await app.keyboard.press("escape");
  expect(app.shows("id:ai-remix-dialog")).toBe(false);
  await app.wait(200);
  expect(app.texts()).not.toContain("Late draft must stay hidden");
  const preview = JSON.parse(app.requests().find((request) => request.url.endsWith("/review-desk/ai-remix"))?.body ?? "{}");
  expect(preview.preview_only).toBe(true);
  expect(preview.new_slug.startsWith("review-desk-remix-")).toBe(true);
  const cancels = app.requests().filter((request) => request.url.endsWith("/ai-remix/cancel"));
  expect(cancels.length).toBe(1);
  expect(JSON.parse(cancels[0].body ?? "{}")).toEqual({ job_id: preview.job_id });
});

test("Cloud artifacts retain exact Inspect selection and full evidence without exposing local Explore or Handoff", async () => {
  const app = await openContactLightbox(720, 480);
  expect(app.enabled("label:Explore Spaces")).toBe(false);
  expect(app.shows("id:artifact-proof-a >> label:Hand off")).toBe(false);
  await app.press("id:artifact-proof-b >> label:Inspect");
  await app.waitFor("id:artifact-evidence-proof-b");
  expect(app.shows("id:artifact-evidence-proof-a")).toBe(false);
  expect(app.shows("label:Distill LCP capsule")).toBe(false);
  await app.press("label:Inspect full evidence");
  await app.waitFor("id:full-artifact-dialog");
  await app.keyboard.press("escape");
  expect(app.shows("id:full-artifact-dialog")).toBe(false);
  expect(app.shows("id:panel-inspector")).toBe(true);
  await app.keyboard.press("mod+k");
  await app.type("label:Search artifacts, Spaces, and actions", "Distill LCP");
  await app.waitFor("No matching commands");
  await app.clear("label:Search artifacts, Spaces, and actions");
  await app.type("label:Search artifacts, Spaces, and actions", "Hand off");
  await app.waitFor("No matching commands");
  await app.keyboard.press("escape");
  await app.keyboard.press("escape");
  await app.keyboard.press("j");
  await app.keyboard.press("j");
  await app.keyboard.press("h");
  expect(app.requests().some((request) => /\/v1\/(context|explore)/.test(request.url))).toBe(false);
  await app.keyboard.press("mod+k");
  await app.type("label:Search artifacts, Spaces, and actions", "Migration report");
  await app.keyboard.press("enter");
  await app.waitFor("id:artifact-evidence-proof-a");
  expect(app.texts()).toContain("Validated 12 tables.");
});
