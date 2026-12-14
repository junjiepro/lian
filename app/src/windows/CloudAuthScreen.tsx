import { cleanup, effect, LayoutAnimation, safeArea, Scroll, signal, Text, untracked, View } from "nsh";
import { t } from "nsh/i18n";
import { requestCloudPasswordReset, SUPABASE_URL_PLACEHOLDER } from "../store/cloud";
import {
  clearCloudAuthError, cloudAuthSubmit, discoverCloudProject, getCloudAuthError,
  getCloudProjectConfig, getWebConfigOrigin, isCloudAuthLoading, isCloudDiscoverLoading,
  isMobileTarget, isWebConfigPrepopulated,
} from "../store/daemon";
import { applyLocalePreference, getLocalePreference, localeSelectItems } from "../store/locale";
import { Button, Icon, motionDuration, prefersReducedMotion, SegmentedControl, Select, TextField } from "../ui";

function animateAuthLayout() {
  if (!prefersReducedMotion()) LayoutAnimation.configureNext(LayoutAnimation.create(motionDuration.layout, "easeOut", "opacity"));
}

/** Cloud gate: email confirmation and recovery are positive outcomes, never auth errors. */
export function CloudAuthScreen() {
  const mode = signal<"login" | "signup" | "reset">("login");
  const email = signal("");
  const password = signal("");
  const cloudWebUrl = signal("");
  const supabaseUrl = signal("");
  const anonKey = signal("");
  const showManualProject = signal(!isWebConfigPrepopulated());
  const notice = signal<{ kind: "confirm_email" | "reset_sent"; email: string } | null>(null);
  const resetSending = signal(false);
  const resetError = signal<string | null>(null);
  let seededKey = "";
  let request = 0;
  cleanup(() => { request += 1; });

  effect(() => {
    const cfg = getCloudProjectConfig();
    const signature = `${cfg.cloudWebUrl ?? ""}|${cfg.supabaseUrl}|${cfg.anonKey}`;
    if (signature === seededKey || (!cfg.supabaseUrl && !cfg.anonKey && !cfg.cloudWebUrl)) return;
    seededKey = signature;
    untracked(() => {
      if (cfg.cloudWebUrl && !cloudWebUrl()) cloudWebUrl.set(cfg.cloudWebUrl);
      if (cfg.supabaseUrl) supabaseUrl.set(cfg.supabaseUrl);
      if (cfg.anonKey) anonKey.set(cfg.anonKey);
      if (cfg.supabaseUrl && cfg.anonKey) showManualProject.set(false);
    });
  });

  const busy = () => isCloudAuthLoading() || isCloudDiscoverLoading() || resetSending();
  const setMode = (next: "login" | "signup" | "reset") => {
    if (busy()) return;
    request += 1;
    animateAuthLayout();
    mode.set(next);
    notice.set(null);
    resetError.set(null);
    clearCloudAuthError();
  };
  const handleDiscover = async () => {
    if (!cloudWebUrl().trim() || busy()) return;
    const current = ++request;
    const found = await discoverCloudProject(cloudWebUrl().trim());
    if (current !== request || !found) return;
    cloudWebUrl.set(found.cloudWebUrl);
    supabaseUrl.set(found.supabaseUrl);
    anonKey.set(found.supabaseAnonKey);
    animateAuthLayout();
    showManualProject.set(false);
  };
  const hasProjectSource = () => (supabaseUrl().trim().length > 0 && anonKey().trim().length > 0) || cloudWebUrl().trim().length > 0;
  const canSubmit = () => email().trim().length > 0 && (mode() === "reset" || password().length >= 6) && hasProjectSource() && !busy();
  const submit = async () => {
    if (!canSubmit()) return;
    const current = ++request;
    const submittedEmail = email().trim();
    notice.set(null);
    resetError.set(null);
    if (mode() === "reset") {
      clearCloudAuthError();
      resetSending.set(true);
      try {
        let url = supabaseUrl().trim();
        let key = anonKey().trim();
        if (!url || !key) {
          const found = await discoverCloudProject(cloudWebUrl());
          if (current !== request) return;
          if (!found) return;
          url = found.supabaseUrl;
          key = found.supabaseAnonKey;
        }
        await requestCloudPasswordReset(url, key, submittedEmail);
        if (current !== request) return;
        animateAuthLayout();
        notice.set({ kind: "reset_sent", email: submittedEmail });
      } catch (error) {
        if (current === request) resetError.set(error instanceof Error ? error.message : String(error));
      } finally {
        if (current === request) resetSending.set(false);
      }
      return;
    }
    const result = await cloudAuthSubmit(mode() === "signup" ? "signup" : "login", submittedEmail,
      password(), supabaseUrl(), anonKey(), cloudWebUrl());
    if (current !== request) return;
    if (result?.kind === "confirm_email") {
      password.set("");
      animateAuthLayout();
      notice.set(result);
    }
  };
  const fieldSize = () => isMobileTarget ? "md" : "sm";
  const error = () => resetError() ?? getCloudAuthError();

  return <View class="flex-1 bg-background" style={{ paddingTop: safeArea().top, paddingBottom: safeArea().bottom,
    paddingLeft: safeArea().left, paddingRight: safeArea().right }}>
    <Scroll class="flex-1" contentClass="px-4 py-10">
      <View class="flex-1 items-center justify-center">
        <View class="w-full max-w-md gap-5 rounded-(--radius) border border-border bg-card p-6">
          <View class="gap-2">
            <View class="flex-row items-center justify-between gap-2">
              <View class="flex-row items-center gap-2"><Text class="text-xl font-semibold text-foreground">{t("app.name")}</Text><Icon name="cloud" tone="muted-foreground" /></View>
              <Select items={localeSelectItems()} value={getLocalePreference()} accessibilityLabel={t("locale.label")}
                size={isMobileTarget ? "md" : "xs"} onChange={(value) => {
                  if (value === "system" || value === "en" || value === "zh-CN") applyLocalePreference(value);
                }} />
            </View>
            <Text class="text-sm text-muted-foreground">{mode() === "reset" ? t("cloud.reset_password") : t("cloud.auth_subtitle")}</Text>
          </View>
          <If when={mode() !== "reset"}>
            <SegmentedControl accessibilityLabel="Cloud account action" value={mode()} size={fieldSize()} disabled={busy()}
              items={[{ value: "login", label: t("cloud.sign_in") }, { value: "signup", label: t("cloud.create_account") }]}
              onChange={(value) => setMode(value === "signup" ? "signup" : "login")} />
          </If>
          <If when={notice()}>{(message) => <View class="gap-2 rounded-(--radius) bg-status-ok-soft px-3 py-3" accessibilityLiveRegion="polite">
            <View class="flex-row items-center gap-2"><Icon name="check" tone="status-ok" />
              <Text role="header" class="flex-1 text-base font-semibold text-status-ok">{message().kind === "confirm_email" ? t("cloud.confirm_email_title") : t("cloud.reset_password")}</Text>
            </View>
            <Text class="text-base text-foreground">{t(message().kind === "confirm_email" ? "cloud.confirm_email_body" : "cloud.reset_sent", { email: message().email })}</Text>
            <Button label={t("cloud.back_to_sign_in")} variant="ghost" disabled={busy()} onPress={() => setMode("login")} />
          </View>}</If>
          <View class="gap-3">
            <TextField label={t("cloud.email")} value={email()} onChange={email.set} placeholder={t("cloud.email_placeholder")}
              keyboardType="email-address" autoCapitalize="none" autoCorrect={false}
              returnKeyType={mode() === "reset" ? "done" : "next"} onSubmit={() => { if (mode() === "reset") void submit(); }} size={fieldSize()} />
            <If when={mode() !== "reset"}>
              <TextField label={t("cloud.password")}
                value={password()} onChange={password.set} onSubmit={() => void submit()}
                placeholder={t("cloud.password_placeholder")} masked autoCapitalize="none" autoCorrect={false} returnKeyType="done" size={fieldSize()} />
            </If>
            <If when={mode() === "login"}><Button label={t("cloud.forgot_password")}
              variant="ghost" disabled={busy()} onPress={() => setMode("reset")} /></If>
            <If when={isMobileTarget || !isWebConfigPrepopulated()}>
              <View class="gap-2 border-t border-border pt-2">
                <TextField label={t("cloud.cloud_web_url")} value={cloudWebUrl()} onChange={cloudWebUrl.set} onSubmit={() => void handleDiscover()}
                  placeholder={t("cloud.cloud_web_url_placeholder")} keyboardType="url" autoCapitalize="none" autoCorrect={false} size={fieldSize()} />
                <Button label={isCloudDiscoverLoading() ? t("cloud.discovering") : t("cloud.discover_button")}
                  size={isMobileTarget ? "md" : "xs"} disabled={!cloudWebUrl().trim() || busy()} onPress={() => void handleDiscover()} />
              </View>
            </If>
            <View class="gap-2 border-t border-border pt-2">
              <View class="flex-row items-center justify-between gap-2">
                <Text class="text-xs font-semibold text-muted-foreground">{t(isWebConfigPrepopulated() ? "cloud.project_heading" : "cloud.manual_project_heading")}</Text>
                <Button label={showManualProject() ? t("cloud.hide") : t("cloud.configure")} size={isMobileTarget ? "md" : "xs"}
                  variant="ghost" onPress={() => { animateAuthLayout(); showManualProject.update((shown) => !shown); }} />
              </View>
              <If when={showManualProject()} else={<View class="gap-0.5">
                <If when={isWebConfigPrepopulated() && Boolean(getWebConfigOrigin())}>
                  <Text class="text-xs text-status-ok line-clamp-1">{t("cloud.discovered_badge", { origin: getWebConfigOrigin() ?? "" })}</Text>
                </If>
                <Text class="text-xs text-muted-foreground line-clamp-1">{supabaseUrl()}</Text>
              </View>}>
                <View class="gap-2.5">
                  <TextField label={t("cloud.project_url")} value={supabaseUrl()} onChange={supabaseUrl.set} placeholder={SUPABASE_URL_PLACEHOLDER}
                    keyboardType="url" autoCapitalize="none" autoCorrect={false} size={fieldSize()} />
                  <TextField label={t("cloud.anon_key")} value={anonKey()} onChange={anonKey.set} onSubmit={() => void submit()}
                    placeholder={t("cloud.anon_key_placeholder")} autoCapitalize="none" autoCorrect={false} helper={t("cloud.anon_key_helper")} size={fieldSize()} />
                </View>
              </If>
            </View>
          </View>
          <If when={error()}><View class="flex-row items-center gap-2 rounded-(--radius) bg-status-failed-soft px-3 py-2">
            <Icon name="alert-triangle" size="sm" tone="status-failed" /><Text role="alert" class="flex-1 text-sm text-status-failed">{error()}</Text>
          </View></If>
          <Button label={mode() === "reset" ? resetSending() ? t("cloud.sending_reset") : t("cloud.reset_password")
            : isCloudAuthLoading() ? mode() === "signup" ? t("cloud.creating_account") : t("cloud.signing_in")
              : mode() === "signup" ? t("cloud.submit_signup") : t("cloud.submit_login")}
            variant="primary" size="md" loading={isCloudAuthLoading() || resetSending()} disabled={!canSubmit()} onPress={() => void submit()} />
          <If when={mode() === "reset" && !notice()}><Button label={t("cloud.back_to_sign_in")} variant="ghost" disabled={busy()} onPress={() => setMode("login")} /></If>
          <View class="gap-1 border-t border-border pt-2">
            <Text class="text-xs text-muted-foreground">{t("cloud.hint_desktop_pair")}</Text>
            <Text class="text-xs text-muted-foreground">{t("cloud.hint_privacy")}</Text>
          </View>
        </View>
      </View>
    </Scroll>
  </View>;
}
