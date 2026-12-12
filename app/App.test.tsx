import { expect, open, test, type OpenOptions } from "nsh/test";
import type { ContextCapsule, ExploreSpaceEntry, SpaceRecord } from "./src/store/types";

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

async function openContactLightbox(width: number, height: number, network: OpenOptions["network"] = {}) {
  const now = new Date().toISOString();
  const task = (id: string, title: string, status: string) => ({
    user_id: "user-123", node_id: "node-gpu-1", task_id: id, title, status,
    source_id: "claude-code", kind: "agent.session", severity: "info", badge: status,
    summary: "", tags: [], metrics_json: [], actions_json: [], updated_at: now,
  });
  const app = await open("./App.tsx", {
    platform: "web", locale: "en-US", width, height, reducedMotion: true,
    modules: { nsh: { "UrlScheme.url": `${CLOUD_WEB_ORIGIN}/` } },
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
  const app = await open("./App.tsx", {
    platform: "web", locale: "en-US", width: 1120, height: 740,
    modules: { nsh: { "UrlScheme.url": `${LOCAL_WEB_ORIGIN}/` } },
    network: {
      [`GET ${LOCAL_WEB_ORIGIN}/api/lian-config.json*`]: { body: { mode: "local", daemon_http_url: LOCAL_WEB_ORIGIN, app_version: "0.1.0" } },
      [`GET ${LOCAL_WEB_ORIGIN}/v1/onboarding/detect*`]: { body: { completed: false, tools } },
      [`POST ${LOCAL_WEB_ORIGIN}/v1/onboarding/apply`]: (request) => {
        const body = JSON.parse(request.body ?? "{}");
        expect(body).toEqual(body.dismiss_only ? { configure_hooks: [], dismiss_only: true } : { configure_hooks: ["claude-code"] });
        return { body: { ok: true, completed: true, configured: body.configure_hooks, errors: [] } };
      },
    },
  });
  await app.waitFor("id:onboarding-wizard");
  for (const tool of tools) expect(app.shows(`id:onboarding-tool-${tool.id}`)).toBe(true);
  for (const state of ["Detected", "Not found", "Hooks active"]) expect(app.texts()).toContain(state);
  expect(app.accessibility("id:onboarding-tool-claude-code >> role:checkbox")?.checked).toBe("true");
  expect(app.enabled("id:onboarding-tool-codex >> role:checkbox")).toBe(false);
  await app.keyboard.press("mod+k");
  expect(app.shows("id:command-palette")).toBe(false);
  await app.press("Wire Hooks & Start");
  await app.waitUntil(() => !app.shows("id:onboarding-wizard"));
  expect(app.storage()["lian:onboarding_v2_done"] ).toBe("true");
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

test("Mobile companion target (iOS) auto-discovers Supabase config from Cloud Web URL and signs in", async () => {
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
  expect(app.shows("label:Show running agents")).toBe(false);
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
  await app.type("label:Search artifacts, Spaces, and actions", "Open");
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
const capsuleFixture: ContextCapsule = {
  schema: "lian.lcp/v1", id: "cap-delivery", origin_agent: "claude-code", origin_task_id: "delivery",
  goal: "Review additive migration.", verified_facts: ["Validated 12 tables."], decisions: [], changed_files: ["schema.sql"],
  artifact_ids: ["proof-a"], open_questions: [], env: { git_branch: "migration-review" }, created_at: 2,
};

test("Explore categories and search preserve explicit exec review; AI Remix retries only after a permission grant", async () => {
  const approved = { ...reviewSpace, exec_approved: true, approved_exec: [["cargo", "check"]], pending_exec: [], updated_at: 2 };
  const aiSpace = { ...approved, manifest: { ...reviewSpace.manifest, id: "review-ai", name: "AI review",
    attention: { ...reviewSpace.manifest.attention, mode: "decisions_only" } }, updated_at: 3 };
  const app = await openContactLightbox(1120, 740, {
    [`GET ${LOCAL_WEB_ORIGIN}/v1/explore*`]: { body: [reviewEntry,
      { ...reviewEntry, id: "research-desk", name: "Research desk", category: "research", requires_exec: false }] },
    [`POST ${LOCAL_WEB_ORIGIN}/v1/spaces/remix`]: (request) => ({ body: JSON.parse(request.body ?? "{}").approve_permissions ? approved : reviewSpace }),
    [`POST ${LOCAL_WEB_ORIGIN}/v1/spaces/review-copy/approve`]: { body: approved },
    [`POST ${LOCAL_WEB_ORIGIN}/v1/spaces/review-copy/ai-remix`]: (request) => {
      const granted = JSON.parse(request.body ?? "{}").approve_new_permissions;
      return { body: { ok: granted, space: granted ? aiSpace : null, stages: [
        { step: "stage", status: "done" }, { step: "edit", status: "done" }, { step: "validate", status: "done" },
      ], validation: { valid: true, errors: [], warnings: [], requested_exec: [["cargo", "check"]], new_exec: [["cargo", "check"]] },
        requires_permission_approval: !granted, pending_exec: granted ? [] : [["cargo", "check"]] } };
    },
  });
  await app.press("label:Explore Spaces");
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
  await app.press("id:explore-review-desk >> label:Remix");
  expect(app.requests().filter((request) => request.url.endsWith("/v1/spaces/remix"))).toEqual([]);
  app.onDialog((dialog) => { expect(dialog.buttons).toContain("Remix & Approve exec"); return "Remix read-only"; });
  await app.press("id:explore-review-desk >> label:Remix");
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
  app.onDialog((dialog) => { expect(dialog.title).toBe("Permission diff"); expect(dialog.message).toContain('["cargo","check"]'); return "Grant execution"; });
  await app.press("label:Run AI Remix");
  await app.waitFor("AI review");
  expect(app.shows("id:ai-remix-dialog")).toBe(false);
  expect(app.texts()).toContain("Approve production migration?");
  expect(app.texts()).not.toContain("Migration report");
  const retries = app.requests().filter((request) => request.url.endsWith("/ai-remix")).map((request) => JSON.parse(request.body ?? "{}"));
  expect(retries).toEqual([
    { prompt: "Observe migration checks", agent: "codex", approve_new_permissions: false },
    { prompt: "Observe migration checks", agent: "codex", approve_new_permissions: true, approved_exec: [["cargo", "check"]] },
  ]);
  await app.press("label:Explore Spaces");
  await app.waitFor("id:explore-review-desk");
  app.onDialog((dialog) => dialog.buttons.includes("Approve exec") ? "Approve exec" : "Remix & Approve exec");
  await app.press("id:explore-review-desk >> label:Remix");
  await app.waitFor("id:space-header");
  const remixes = app.requests().filter((request) => request.url.endsWith("/v1/spaces/remix"));
  expect(JSON.parse(remixes[1].body ?? "{}").approve_permissions).toBe(false);
  const grants = app.requests().filter((request) => request.url.endsWith("/approve"));
  expect(grants.length).toBe(2);
  expect(JSON.parse(grants[1].body ?? "{}")).toMatchObject({ exec: [["cargo", "check"]], approve_all: false });
});

test("At 720×480 Handoff menus distill grounded LCP, launch agent targets, copy Markdown, and expose palette actions", async () => {
  const markdown = "# Lian Context Packet — cap-delivery\n\n## Goal\nReview additive migration.\n";
  const app = await openContactLightbox(720, 480, {
    [`POST ${LOCAL_WEB_ORIGIN}/v1/context/distill`]: { body: capsuleFixture },
    [`POST ${LOCAL_WEB_ORIGIN}/v1/context/handoff`]: (request) => {
      const body = JSON.parse(request.body ?? "{}");
      return { body: { ok: true, capsule: capsuleFixture, target_agent: body.target_agent, handoff_file: "cap-delivery.md", markdown,
        command: [body.target_agent, "cap-delivery.md"], command_display: "Read cap-delivery.md", launched: body.launch, message: "Context packet written." } };
    },
  });
  await app.press("id:artifact-proof-a >> label:Hand off");
  await app.press("label:Distill LCP capsule");
  await app.waitFor("Capsule ready for handoff");
  expect(JSON.parse(app.requests().find((request) => request.url.endsWith("/distill"))?.body ?? "{}")).toMatchObject({ task_id: "delivery" });
  for (const target of ["Codex", "Claude Code", "OpenCode"]) {
    await app.press("id:artifact-proof-a >> label:Hand off");
    await app.press(`label:Hand off to ${target}`);
    await app.waitFor(`Handed off to ${target}`);
  }
  await app.press("id:artifact-proof-a >> label:Hand off");
  await app.press("label:Copy LCP capsule");
  await app.waitFor("Clipboard write requested");
  expect(app.clipboardItem()?.text).toBe(markdown);
  const handoffs = app.requests().filter((request) => request.url.endsWith("/handoff")).map((request) => JSON.parse(request.body ?? "{}"));
  expect(handoffs.map((body) => body.target_agent)).toEqual(["codex", "claude-code", "opencode", "clipboard"]);
  expect(handoffs[3].launch).toBe(false);
  await app.press("id:artifact-proof-a >> label:Inspect");
  await app.waitFor("Latest capsule: cap-delivery");
  await app.keyboard.press("mod+k");
  await app.type("label:Search artifacts, Spaces, and actions", "Distill LCP");
  await app.keyboard.press("enter");
  await app.waitFor("Capsule ready for handoff");
  expect(app.requests().filter((request) => request.url.endsWith("/distill")).length).toBe(2);
  await app.keyboard.press("escape");
  await app.keyboard.press("j");
  await app.keyboard.press("j");
  await app.keyboard.press("h");
  await app.waitFor("Handed off to Codex");
  expect(app.requests().filter((request) => request.url.endsWith("/handoff")).length).toBe(5);
  await app.rightClick("id:artifact-proof-a");
  await app.press("label:Copy LCP capsule");
  expect(app.clipboardItem()?.text).toBe(markdown);
});
