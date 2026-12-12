import { expect, open, test } from "nsh/test";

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

async function openContactLightbox(width: number, height: number) {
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

test("Terminal idiom stays local-first without desktop HUD or GUI updater", async () => {
  const app = await open("./App.tsx", {
    platform: "linux",
    locale: "en-US",
    width: 1120,
    height: 640,
    modules: {
      nsh: { "platform.idiom": "terminal" },
      "nsh/updater": {
        checkForUpdate: async () => ({ version: "9.0.0", canInstall: true }),
      },
    },
  });
  await app.waitFor("Tab: focus | Enter: activate | Esc: back | Ctrl+C: quit");
  expect(app.texts()).not.toContain("Float HUD");
  expect(app.texts()).not.toContain("Sign In to Lian Cloud");
  expect(app.texts()).not.toContain("Update v9.0.0 available");
  expect(app.storage()["lian:updater:last_check_ms"]).toBeUndefined();
  await app.press("Sources");
  await app.waitFor("Sources & Plugins");
  await app.keyboard.press("escape");
  expect(app.texts()).not.toContain("Sources & Plugins");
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
