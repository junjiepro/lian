import { effect, safeArea, Scroll, signal, Text, View } from "nsh";
import { t } from "nsh/i18n";
import { SUPABASE_URL_PLACEHOLDER } from "../store/cloud";
import {
  cloudAuthSubmit,
  discoverCloudProject,
  getCloudAuthError,
  getCloudProjectConfig,
  getWebConfigOrigin,
  isCloudAuthLoading,
  isCloudDiscoverLoading,
  isMobileTarget,
  isWebConfigPrepopulated,
} from "../store/daemon";
import {
  applyLocalePreference,
  getLocalePreference,
  type LocalePreference,
  localeSelectItems,
} from "../store/locale";
import { Button } from "../ui/Button";
import { Select } from "../ui/Select";
import { StatusBadge } from "../ui/StatusBadge";
import { TextField } from "../ui/TextField";

/**
 * M4.2 / M4.3 / M5.3 Mandatory-Login Gate for Cloud Platform Web & Mobile (iOS / Android).
 * - On Cloud Platform Web with `/api/lian-config.json` (`mode: "cloud"`), Supabase URL & key
 *   are pre-populated and collapsed so users only type Email + Password.
 * - On Mobile / unconfigured Web, users can auto-discover from a Cloud Web URL or expand
 *   Manual Supabase Project settings.
 */
export function CloudAuthScreen() {
  const mode = signal<"login" | "signup">("login");
  const email = signal("");
  const password = signal("");
  const cloudWebUrl = signal("");
  const supabaseUrl = signal("");
  const anonKey = signal("");
  const showManualProject = signal(!isWebConfigPrepopulated());
  const seededKey = signal("");

  effect(() => {
    const cfg = getCloudProjectConfig();
    const sig = `${cfg.cloudWebUrl ?? ""}|${cfg.supabaseUrl}|${cfg.anonKey}`;
    if (sig !== seededKey() && (cfg.supabaseUrl.length > 0 || cfg.anonKey.length > 0 || (cfg.cloudWebUrl ?? "").length > 0)) {
      if (cfg.cloudWebUrl && !cloudWebUrl()) cloudWebUrl.set(cfg.cloudWebUrl);
      if (cfg.supabaseUrl) supabaseUrl.set(cfg.supabaseUrl);
      if (cfg.anonKey) anonKey.set(cfg.anonKey);
      if (cfg.supabaseUrl.length > 0 && cfg.anonKey.length > 0) {
        showManualProject.set(false);
      }
      seededKey.set(sig);
    }
  });

  const handleDiscover = async () => {
    const url = cloudWebUrl().trim();
    if (!url || isCloudDiscoverLoading()) return;
    const found = await discoverCloudProject(url);
    if (found) {
      cloudWebUrl.set(found.cloudWebUrl);
      supabaseUrl.set(found.supabaseUrl);
      anonKey.set(found.supabaseAnonKey);
      showManualProject.set(false);
    }
  };

  const hasProjectSource = () =>
    (supabaseUrl().trim().length > 0 && anonKey().trim().length > 0) ||
    cloudWebUrl().trim().length > 0;

  const canSubmit = () =>
    email().trim().length > 0 &&
    password().length >= 6 &&
    hasProjectSource() &&
    !isCloudAuthLoading() &&
    !isCloudDiscoverLoading();

  const submit = () => {
    if (!canSubmit()) return;
    void cloudAuthSubmit(
      mode(),
      email(),
      password(),
      supabaseUrl(),
      anonKey(),
      cloudWebUrl(),
    );
  };

  const insets = () => safeArea();
  const fieldSize = () => (isMobileTarget ? "md" : "sm");

  return (
    <View
      class="flex-1 bg-background"
      style={{
        paddingTop: insets().top,
        paddingBottom: insets().bottom,
        paddingLeft: insets().left,
        paddingRight: insets().right,
      }}
    >
      <Scroll class="flex-1">
        <View class="flex-1 items-center justify-center px-4 py-10">
          <View class="w-full max-w-md flex-col gap-5 rounded-(--radius) border border-border bg-card p-6">
            {/* Brand & Locale Switcher Header */}
            <View class="flex-col gap-2">
              <View class="flex-row items-center justify-between gap-2">
                <View class="flex-row items-center gap-2">
                  <Text class="text-xl font-semibold text-foreground">{t("app.name")}</Text>
                  <StatusBadge status="running" label={t("cloud.badge")} />
                </View>
                <Select
                  items={localeSelectItems()}
                  value={getLocalePreference()}
                  accessibilityLabel={t("locale.label")}
                  size="xs"
                  onChange={(v) => {
                    if (v === "system" || v === "en" || v === "zh-CN") {
                      applyLocalePreference(v as LocalePreference);
                    }
                  }}
                />
              </View>
              <Text class="text-xs text-muted-foreground">{t("cloud.auth_subtitle")}</Text>
            </View>

            {/* Sign In / Create Account Switcher */}
            <View class="flex-row items-center gap-1.5 rounded-(--radius) bg-muted p-1">
              <View class="flex-1">
                <Button
                  label={t("cloud.sign_in")}
                  size={isMobileTarget ? "md" : "sm"}
                  variant="ghost"
                  selected={mode() === "login"}
                  onPress={() => mode.set("login")}
                />
              </View>
              <View class="flex-1">
                <Button
                  label={t("cloud.create_account")}
                  size={isMobileTarget ? "md" : "sm"}
                  variant="ghost"
                  selected={mode() === "signup"}
                  onPress={() => mode.set("signup")}
                />
              </View>
            </View>

            {/* Auth Form */}
            <View class="flex-col gap-3">
              <TextField
                label={t("cloud.email")}
                value={email()}
                onChange={(v) => email.set(v)}
                placeholder={t("cloud.email_placeholder")}
                keyboardType="email-address"
                autoCapitalize="none"
                autoCorrect={false}
                returnKeyType="next"
                size={fieldSize()}
              />

              <TextField
                label={t("cloud.password")}
                value={password()}
                onChange={(v) => password.set(v)}
                onSubmit={submit}
                placeholder={t("cloud.password_placeholder")}
                masked
                autoCapitalize="none"
                autoCorrect={false}
                returnKeyType="done"
                size={fieldSize()}
              />

              {/* Cloud Web URL Auto-Discovery (shown on Mobile or when not same-origin pre-populated) */}
              <If when={isMobileTarget || !isWebConfigPrepopulated()}>
                <View class="flex-col gap-2 pt-2 border-t border-border">
                  <TextField
                    label={t("cloud.cloud_web_url")}
                    value={cloudWebUrl()}
                    onChange={(v) => cloudWebUrl.set(v)}
                    onSubmit={() => void handleDiscover()}
                    placeholder={t("cloud.cloud_web_url_placeholder")}
                    keyboardType="url"
                    autoCapitalize="none"
                    autoCorrect={false}
                    size={fieldSize()}
                  />
                  <Button
                    label={
                      isCloudDiscoverLoading()
                        ? t("cloud.discovering")
                        : t("cloud.discover_button")
                    }
                    size="xs"
                    variant="secondary"
                    disabled={!cloudWebUrl().trim() || isCloudDiscoverLoading()}
                    onPress={() => void handleDiscover()}
                  />
                </View>
              </If>

              {/* Collapsible Manual Supabase Project Settings */}
              <View class="flex-col gap-2 pt-2 border-t border-border">
                <View class="flex-row items-center justify-between gap-2">
                  <Text class="text-xs font-semibold text-muted-foreground">
                    {isWebConfigPrepopulated()
                      ? t("cloud.project_heading")
                      : t("cloud.manual_project_heading")}
                  </Text>
                  <Button
                    label={showManualProject() ? t("cloud.hide") : t("cloud.configure")}
                    size="xs"
                    variant="ghost"
                    onPress={() => showManualProject.update((v) => !v)}
                  />
                </View>

                <If
                  when={showManualProject()}
                  else={
                    <View class="flex-col gap-0.5">
                      <If when={isWebConfigPrepopulated() && Boolean(getWebConfigOrigin())}>
                        <Text class="text-xs text-status-ok line-clamp-1">
                          {t("cloud.discovered_badge", { origin: getWebConfigOrigin() ?? "" })}
                        </Text>
                      </If>
                      <Text class="text-xs text-muted-foreground line-clamp-1">
                        {supabaseUrl()}
                      </Text>
                    </View>
                  }
                >
                  <View class="flex-col gap-2.5">
                    <TextField
                      label={t("cloud.project_url")}
                      value={supabaseUrl()}
                      onChange={(v) => supabaseUrl.set(v)}
                      placeholder={SUPABASE_URL_PLACEHOLDER}
                      keyboardType="url"
                      autoCapitalize="none"
                      autoCorrect={false}
                      size={fieldSize()}
                    />
                    <TextField
                      label={t("cloud.anon_key")}
                      value={anonKey()}
                      onChange={(v) => anonKey.set(v)}
                      onSubmit={submit}
                      placeholder={t("cloud.anon_key_placeholder")}
                      autoCapitalize="none"
                      autoCorrect={false}
                      helper={t("cloud.anon_key_helper")}
                      size={fieldSize()}
                    />
                  </View>
                </If>
              </View>
            </View>

            {/* Error Banner */}
            <If when={Boolean(getCloudAuthError())}>
              <View class="rounded-(--radius) border border-status-failed/40 bg-status-failed-soft px-3 py-2">
                <Text class="text-xs font-medium text-status-failed">
                  {getCloudAuthError()}
                </Text>
              </View>
            </If>

            {/* Primary Action */}
            <Button
              label={
                isCloudAuthLoading()
                  ? mode() === "signup"
                    ? t("cloud.creating_account")
                    : t("cloud.signing_in")
                  : mode() === "signup"
                    ? t("cloud.submit_signup")
                    : t("cloud.submit_login")
              }
              variant="primary"
              size="md"
              disabled={!canSubmit()}
              onPress={submit}
            />

            {/* Privacy & Desktop Pairing Hint */}
            <View class="flex-col gap-1 pt-2 border-t border-border">
              <Text class="text-xs text-muted-foreground">{t("cloud.hint_desktop_pair")}</Text>
              <Text class="text-xs text-muted-foreground">{t("cloud.hint_privacy")}</Text>
            </View>
          </View>
        </View>
      </Scroll>
    </View>
  );
}
