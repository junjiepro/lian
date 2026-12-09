import { platform, UrlScheme } from "nsh";

export type WebRuntimeMode = "local" | "cloud";

/**
 * Public runtime config returned by `GET /api/lian-config.json`
 * (and static fallback `GET /.well-known/lian-cloud.json`).
 */
export interface LianWebConfig {
  version: string;
  mode: WebRuntimeMode;
  app_version?: string | null;
  supabase_url?: string | null;
  supabase_anon_key?: string | null;
  daemon_http_url?: string | null;
  daemon_ws_url?: string | null;
  default_locale?: string | null;
  update_manifest_url?: string | null;
}

export interface ResolvedWebRuntime {
  mode: WebRuntimeMode;
  daemonHost?: string | null;
  supabaseUrl?: string | null;
  supabaseAnonKey?: string | null;
  cloudWebUrl?: string | null;
  appVersion?: string | null;
  defaultLocale?: string | null;
  updateManifestUrl?: string | null;
  fromConfigEndpoint: boolean;
}

function isLocalhostUrl(raw: string): boolean {
  try {
    const parsed = new URL(raw);
    return (
      parsed.hostname === "localhost" ||
      parsed.hostname === "127.0.0.1" ||
      parsed.hostname === "::1" ||
      parsed.hostname === "[::1]"
    );
  } catch {
    return false;
  }
}

function normalizeOrigin(raw: string): string {
  const trimmed = raw.trim().replace(/\/+$/, "");
  if (!trimmed) return "";
  try {
    const u = new URL(trimmed);
    return u.origin;
  } catch {
    return trimmed;
  }
}

export function extractHostFromUrl(raw?: string | null): string | null {
  if (!raw) return null;
  try {
    const u = new URL(raw);
    return u.host || null;
  } catch {
    const stripped = raw
      .trim()
      .replace(/^https?:\/\//, "")
      .replace(/^wss?:\/\//, "")
      .split("/")[0];
    return stripped || null;
  }
}

async function fetchJsonWithTimeout<T>(url: string, timeoutMs: number): Promise<T | null> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  try {
    const resp = await fetch(url, { signal: controller.signal });
    if (!resp.ok) return null;
    return (await resp.json()) as T;
  } catch {
    return null;
  } finally {
    clearTimeout(timer);
  }
}

function sameOriginBase(): string {
  try {
    const current = UrlScheme.url();
    if (current && /^https?:\/\//i.test(current)) {
      return new URL(current).origin;
    }
  } catch {
    // UrlScheme.url() may return null in headless tests
  }
  try {
    const loc = (globalThis as { location?: { origin?: string } }).location;
    if (loc?.origin && /^https?:\/\//i.test(loc.origin)) {
      return loc.origin.replace(/\/+$/, "");
    }
  } catch {
    // non-browser runtime
  }
  return "";
}

/**
 * Discover a remote Cloud Platform Web deployment's public Supabase configuration
 * from `<webUrl>/api/lian-config.json` (fallback `<webUrl>/.well-known/lian-cloud.json`).
 */
export async function discoverCloudWebConfig(rawWebUrl: string): Promise<{
  cloudWebUrl: string;
  supabaseUrl: string;
  supabaseAnonKey: string;
  appVersion?: string | null;
  defaultLocale?: string | null;
}> {
  const base = rawWebUrl.trim().replace(/\/+$/, "");
  if (!base) {
    throw new Error("Cloud Web URL is required.");
  }

  const isHttps = base.startsWith("https://");
  const isLocalHttp = base.startsWith("http://") && isLocalhostUrl(base);
  if (!isHttps && !isLocalHttp) {
    throw new Error(
      "Cloud Web URL must use https:// (http:// is only allowed for localhost / 127.0.0.1).",
    );
  }

  const candidates = [
    `${base}/api/lian-config.json`,
    `${base}/.well-known/lian-cloud.json`,
  ];

  for (const url of candidates) {
    const cfg = await fetchJsonWithTimeout<LianWebConfig>(url, 5000);
    if (!cfg) continue;
    if (cfg.mode !== "cloud") {
      throw new Error(`Endpoint ${url} reported mode "${cfg.mode}", expected "cloud".`);
    }
    const sbUrl = (cfg.supabase_url ?? "").trim().replace(/\/+$/, "");
    const sbKey = (cfg.supabase_anon_key ?? "").trim();
    if (!sbUrl || !sbKey) {
      throw new Error(`Config at ${url} is missing supabase_url or supabase_anon_key.`);
    }
    return {
      cloudWebUrl: normalizeOrigin(base),
      supabaseUrl: sbUrl,
      supabaseAnonKey: sbKey,
      appVersion: cfg.app_version ?? null,
      defaultLocale: cfg.default_locale ?? null,
    };
  }

  throw new Error(`Could not load /api/lian-config.json from ${base}.`);
}

/**
 * On Web boot, probe same-origin `/api/lian-config.json` (fallback `/.well-known/lian-cloud.json`)
 * to choose between Local Mode (`mode: "local"`) and Cloud Platform Mode (`mode: "cloud"`).
 */
export async function resolveRuntimeWebConfig(): Promise<ResolvedWebRuntime> {
  if (platform.os !== "web") {
    return { mode: "local", fromConfigEndpoint: false };
  }

  const origin = sameOriginBase();
  const candidates = [
    `${origin}/api/lian-config.json`,
    `${origin}/.well-known/lian-cloud.json`,
  ];

  for (const url of candidates) {
    const cfg = await fetchJsonWithTimeout<LianWebConfig>(url, 2500);
    if (!cfg || (cfg.mode !== "local" && cfg.mode !== "cloud")) continue;

    if (cfg.mode === "local") {
      const host =
        extractHostFromUrl(cfg.daemon_ws_url) ??
        extractHostFromUrl(cfg.daemon_http_url) ??
        extractHostFromUrl(origin) ??
        "127.0.0.1:47291";
      return {
        mode: "local",
        daemonHost: host,
        appVersion: cfg.app_version ?? null,
        defaultLocale: cfg.default_locale ?? null,
        fromConfigEndpoint: true,
      };
    }

    return {
      mode: "cloud",
      supabaseUrl: (cfg.supabase_url ?? "").trim().replace(/\/+$/, "") || null,
      supabaseAnonKey: (cfg.supabase_anon_key ?? "").trim() || null,
      cloudWebUrl: origin || null,
      appVersion: cfg.app_version ?? null,
      defaultLocale: cfg.default_locale ?? null,
      updateManifestUrl: cfg.update_manifest_url ?? null,
      fromConfigEndpoint: true,
    };
  }

  // Fallback when /api/lian-config.json returns 404 or is unreachable:
  // if running on localhost and /v1/health answers 200, treat as Local Mode.
  if (origin && isLocalhostUrl(origin)) {
    const health = await fetchJsonWithTimeout<{ ok?: boolean }>(`${origin}/v1/health`, 1500);
    if (health?.ok) {
      return {
        mode: "local",
        daemonHost: extractHostFromUrl(origin) ?? "127.0.0.1:47291",
        fromConfigEndpoint: false,
      };
    }
  }

  return {
    mode: "cloud",
    cloudWebUrl: origin || null,
    fromConfigEndpoint: false,
  };
}
