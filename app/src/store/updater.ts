import { appInfo, openUrl, platform, Storage, signal } from "nsh";
import { t } from "nsh/i18n";
import {
  type AppUpdate,
  checkForUpdate,
  downloadUpdate,
  installAndRestart,
  installOnQuit,
  promptForUpdate,
} from "nsh/updater";
import { currentBcp47Locale } from "./locale";
import { resolveRuntimeWebConfig } from "./webConfig";

export const RUNNING_APP_VERSION = appInfo().version ?? "0.0.0";
const LAST_CHECK_STORAGE_KEY = "lian:updater:last_check_ms";
const CHECK_THROTTLE_MS = 6 * 60 * 60 * 1000;

const availableUpdate = signal<AppUpdate | null>(null);
const webNewVersion = signal<string | null>(null);
const downloading = signal(false);
const downloadPercent = signal<number | null>(null);
const readyToInstall = signal(false);
const dismissed = signal(false);
const statusNotice = signal<string | null>(null);

export const getAvailableUpdate = () => availableUpdate();
export const getWebNewVersion = () => webNewVersion();
export const isUpdateDownloading = () => downloading();
export const getUpdateDownloadPercent = () => downloadPercent();
export const isUpdateReadyToInstall = () => readyToInstall();
export const isUpdateDismissed = () => dismissed();
export const getUpdateNotice = () => statusNotice();

export function compareSemver(a: string, b: string): number {
  const parse = (v: string) =>
    v
      .trim()
      .replace(/^v/i, "")
      .split("-")[0]
      .split(".")
      .map((n) => Number.parseInt(n, 10) || 0);
  const pa = parse(a);
  const pb = parse(b);
  for (let i = 0; i < 3; i++) {
    const diff = (pa[i] ?? 0) - (pb[i] ?? 0);
    if (diff !== 0) return diff > 0 ? 1 : -1;
  }
  return 0;
}

export function setWebConfigVersion(remoteVersion?: string | null) {
  if (!remoteVersion) return;
  if (compareSemver(remoteVersion, RUNNING_APP_VERSION) > 0) {
    webNewVersion.set(remoteVersion.replace(/^v/i, ""));
    dismissed.set(false);
  }
}

export function dismissUpdateBanner() {
  dismissed.set(true);
}

/**
 * Silent startup check (throttled to once every 6 hours on Desktop/Mobile).
 * On Web, compares `/api/lian-config.json` `app_version` against RUNNING_APP_VERSION.
 */
export async function checkUpdatesOnStartup(force = false): Promise<void> {
  // Packaged TUI updates with the combined archive, not the native GUI feed.
  if (platform.idiom === "terminal") return;
  if (platform.os === "web") {
    try {
      const cfg = await resolveRuntimeWebConfig();
      setWebConfigVersion(cfg.appVersion);
    } catch {
      // ignore web check errors
    }
    return;
  }

  if (!force) {
    try {
      const raw = await Storage.getItem(LAST_CHECK_STORAGE_KEY);
      const last = raw ? Number(raw) : 0;
      if (Number.isFinite(last) && Date.now() - last < CHECK_THROTTLE_MS) {
        return;
      }
    } catch {
      // ignore storage errors
    }
  }

  try {
    await Storage.setItem(LAST_CHECK_STORAGE_KEY, String(Date.now()));
  } catch {
    // ignore
  }

  try {
    const found = await checkForUpdate({ locale: currentBcp47Locale() });
    if (found) {
      availableUpdate.set(found);
      dismissed.set(false);
    }
  } catch {
    // Silent on startup when offline or manifest unavailable
  }
}

/**
 * Explicit user-initiated check ("Check for Updates…" in Tray menu or Dashboard).
 */
export async function checkUpdatesInteractive(): Promise<void> {
  dismissed.set(false);
  statusNotice.set(null);

  if (platform.idiom === "terminal") return;
  if (platform.os === "web") {
    const cfg = await resolveRuntimeWebConfig();
    if (cfg.appVersion && compareSemver(cfg.appVersion, RUNNING_APP_VERSION) > 0) {
      webNewVersion.set(cfg.appVersion.replace(/^v/i, ""));
    } else {
      statusNotice.set(t("updater.up_to_date", { version: RUNNING_APP_VERSION }));
    }
    return;
  }

  try {
    const found = await checkForUpdate({ locale: currentBcp47Locale() });
    if (found) {
      availableUpdate.set(found);
      if (found.canInstall) {
        void promptForUpdate({ quiet: false, locale: currentBcp47Locale() }).catch(() => {
          // Built-in prompt unavailable; banner remains visible
        });
      }
    } else {
      statusNotice.set(t("updater.up_to_date", { version: RUNNING_APP_VERSION }));
    }
  } catch {
    // Fallback to NSH built-in prompt so user gets native feedback
    try {
      await promptForUpdate({ quiet: false, locale: currentBcp47Locale() });
    } catch {
      statusNotice.set(t("updater.up_to_date", { version: RUNNING_APP_VERSION }));
    }
  }
}

export async function startUpdateDownload(): Promise<void> {
  const upd = availableUpdate();
  if (!upd) return;

  if (!upd.canInstall) {
    if (upd.url) {
      await openUrl(upd.url).catch(() => {
        // ignore if URL handler unavailable
      });
    }
    return;
  }

  downloading.set(true);
  downloadPercent.set(0);
  try {
    await downloadUpdate(({ received, total }) => {
      if (total && total > 0) {
        downloadPercent.set(Math.min(100, Math.round((received / total) * 100)));
      }
    });
    downloadPercent.set(100);
    readyToInstall.set(true);
  } catch (e) {
    statusNotice.set(e instanceof Error ? e.message : String(e));
  } finally {
    downloading.set(false);
  }
}

export async function applyUpdateAndRestart(): Promise<void> {
  try {
    await installAndRestart();
  } catch (e) {
    statusNotice.set(e instanceof Error ? e.message : String(e));
  }
}

export async function scheduleUpdateOnQuit(): Promise<void> {
  try {
    await installOnQuit();
    dismissed.set(true);
  } catch (e) {
    statusNotice.set(e instanceof Error ? e.message : String(e));
  }
}

export function triggerWebReload(): void {
  const g = globalThis as unknown as { location?: { reload?: () => void } };
  if (typeof g.location?.reload === "function") {
    g.location.reload();
  }
}
