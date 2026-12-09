#!/usr/bin/env node
/**
 * Generate runtime public config (`/api/lian-config.json` + `/.well-known/lian-cloud.json`)
 * and bundle headers & guided installer scripts into a packaged NSH Web output directory.
 *
 * Usage:
 *   LIAN_SUPABASE_URL=https://<ref>.supabase.co \
 *   LIAN_SUPABASE_ANON_KEY=sb_publishable_... \
 *   node scripts/generate-web-config.mjs [--out app/.nsh/out/Lian] [--mode cloud]
 */
import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, "..");

function parseArgs(argv) {
  const args = {
    out: null,
    mode: process.env.LIAN_WEB_MODE || "cloud",
    appVersion: process.env.LIAN_APP_VERSION || "0.1.0",
    defaultLocale: process.env.LIAN_DEFAULT_LOCALE || "en",
    updateManifestUrl: process.env.LIAN_UPDATE_MANIFEST_URL || null,
    daemonHttpUrl: process.env.LIAN_DAEMON_HTTP_URL || null,
    daemonWsUrl: process.env.LIAN_DAEMON_WS_URL || null,
    copyInstallers: true,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === "--out" && argv[i + 1]) {
      args.out = argv[++i];
    } else if (a === "--mode" && argv[i + 1]) {
      args.mode = argv[++i];
    } else if (a === "--app-version" && argv[i + 1]) {
      args.appVersion = argv[++i];
    } else if (a === "--default-locale" && argv[i + 1]) {
      args.defaultLocale = argv[++i];
    } else if (a === "--no-installers") {
      args.copyInstallers = false;
    }
  }
  return args;
}

function resolveOutDir(explicit) {
  if (explicit) return path.resolve(process.cwd(), explicit);
  const candidates = [
    path.join(repoRoot, "app/.nsh/out/Lian"),
    path.join(repoRoot, "app/.nsh/out/web/Lian"),
    path.join(repoRoot, "app/.nsh/out/web"),
  ];
  for (const dir of candidates) {
    if (fs.existsSync(path.join(dir, "index.html"))) {
      return dir;
    }
  }
  return candidates[0];
}

function validatePublishableKey(key) {
  if (!key) return;
  const lower = key.toLowerCase();
  if (lower.startsWith("sb_secret_") || lower.includes("service_role")) {
    throw new Error(
      "Refusing to emit secret/service_role key into public web config. Use a publishable or anon key only.",
    );
  }
  // Decode JWT payload if it looks like a JWT and ensure role !== service_role
  const parts = key.split(".");
  if (parts.length === 3) {
    try {
      const payload = JSON.parse(Buffer.from(parts[1], "base64url").toString("utf8"));
      if (payload && payload.role === "service_role") {
        throw new Error(
          "Refusing to emit a JWT with role=service_role into public web config.",
        );
      }
    } catch (err) {
      if (err instanceof Error && err.message.startsWith("Refusing")) throw err;
    }
  }
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  const mode = args.mode.trim().toLowerCase();
  if (mode !== "cloud" && mode !== "local") {
    throw new Error(`Invalid --mode "${args.mode}"; expected "cloud" or "local".`);
  }

  const outDir = resolveOutDir(args.out);
  fs.mkdirSync(outDir, { recursive: true });

  const config = {
    version: "1",
    mode,
    app_version: args.appVersion,
    default_locale: args.defaultLocale,
  };

  if (mode === "cloud") {
    const supabaseUrl = (process.env.LIAN_SUPABASE_URL || "").trim().replace(/\/+$/, "");
    const supabaseAnonKey = (process.env.LIAN_SUPABASE_ANON_KEY || "").trim();
    if (!supabaseUrl || !supabaseAnonKey) {
      throw new Error(
        "LIAN_SUPABASE_URL and LIAN_SUPABASE_ANON_KEY must be set when generating cloud web config.",
      );
    }
    if (
      !supabaseUrl.startsWith("https://") &&
      !supabaseUrl.startsWith("http://127.0.0.1") &&
      !supabaseUrl.startsWith("http://localhost")
    ) {
      throw new Error("LIAN_SUPABASE_URL must use https:// (or localhost for local testing).");
    }
    validatePublishableKey(supabaseAnonKey);
    config.supabase_url = supabaseUrl;
    config.supabase_anon_key = supabaseAnonKey;
    if (args.updateManifestUrl) {
      config.update_manifest_url = args.updateManifestUrl;
    }
  } else {
    config.daemon_http_url = args.daemonHttpUrl || "http://127.0.0.1:47291";
    config.daemon_ws_url = args.daemonWsUrl || "ws://127.0.0.1:47291/v1/ws";
  }

  const json = `${JSON.stringify(config, null, 2)}\n`;

  const apiDir = path.join(outDir, "api");
  const wellKnownDir = path.join(outDir, ".well-known");
  fs.mkdirSync(apiDir, { recursive: true });
  fs.mkdirSync(wellKnownDir, { recursive: true });

  fs.writeFileSync(path.join(apiDir, "lian-config.json"), json, "utf8");
  fs.writeFileSync(path.join(wellKnownDir, "lian-cloud.json"), json, "utf8");

  const headersSrc = path.join(repoRoot, "deploy/_headers");
  if (fs.existsSync(headersSrc)) {
    fs.copyFileSync(headersSrc, path.join(outDir, "_headers"));
  }

  if (args.copyInstallers) {
    const installerCopies = [
      [path.join(repoRoot, "scripts/install.sh"), path.join(outDir, "install.sh")],
      [path.join(repoRoot, "scripts/install.ps1"), path.join(outDir, "install.ps1")],
      [path.join(repoRoot, "docs/agent-install.md"), path.join(outDir, "install.md")],
    ];
    for (const [src, dst] of installerCopies) {
      if (fs.existsSync(src)) {
        fs.copyFileSync(src, dst);
      }
    }
  }

  console.log(
    JSON.stringify(
      {
        ok: true,
        out_dir: outDir,
        mode,
        app_version: args.appVersion,
        files: [
          path.join(outDir, "api/lian-config.json"),
          path.join(outDir, ".well-known/lian-cloud.json"),
        ],
      },
      null,
      2,
    ),
  );
}

main();
