import { Storage, signal } from "nsh";
import { setLocale as nshSetLocale, t } from "nsh/i18n";

export type LocalePreference = "system" | "en" | "zh-CN";

const STORAGE_LOCALE_KEY = "lian:locale";

const localePref = signal<LocalePreference>("system");
let localeLoaded = false;

export const getLocalePreference = () => localePref();

export function currentBcp47Locale(): string | null {
  const pref = localePref();
  return pref === "system" ? null : pref;
}

export function applyLocalePreference(pref: LocalePreference, persist = true) {
  localePref.set(pref);
  nshSetLocale(pref === "system" ? null : pref);
  if (persist) {
    void Storage.setItem(STORAGE_LOCALE_KEY, pref).catch(() => {
      // Storage may be unavailable in restricted contexts
    });
  }
}

export async function initLocale(defaultLocaleFromConfig?: string | null): Promise<void> {
  if (localeLoaded) return;
  localeLoaded = true;
  try {
    const saved = await Storage.getItem(STORAGE_LOCALE_KEY);
    if (saved === "en" || saved === "zh-CN" || saved === "system") {
      applyLocalePreference(saved, false);
      return;
    }
  } catch {
    // ignore storage errors
  }

  if (defaultLocaleFromConfig === "zh-CN" || defaultLocaleFromConfig === "en") {
    applyLocalePreference(defaultLocaleFromConfig, false);
  }
}

export function localeSelectItems() {
  return [
    { value: "system", title: t("locale.system") },
    { value: "en", title: t("locale.en") },
    { value: "zh-CN", title: t("locale.zh_cn") },
  ];
}

export function formatRelativeTimeLocalized(tsMs: number): string {
  const diffSec = Math.max(0, Math.floor((Date.now() - tsMs) / 1000));
  if (diffSec < 5) return t("time.just_now");
  if (diffSec < 60) return t("time.seconds_ago", { n: diffSec });
  const min = Math.floor(diffSec / 60);
  if (min < 60) return t("time.minutes_ago", { n: min });
  const hr = Math.floor(min / 60);
  if (hr < 24) return t("time.hours_ago", { n: hr });
  return t("time.days_ago", { n: Math.floor(hr / 24) });
}
