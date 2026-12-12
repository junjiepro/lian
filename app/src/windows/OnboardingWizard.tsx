import { effect, Scroll, signal, Text, untracked, View, windowSize } from "nsh";
import { t } from "nsh/i18n";
import {
  applyOnboarding, closeOnboarding, fetchOnboardingDetect, onboardingApplying, onboardingError,
  onboardingLoading, onboardingOpen, onboardingStatus,
} from "../store/daemon";
import { Button, CheckboxField, Dialog, Skeleton, ToolIcon, pushToast } from "../ui";

/** A short, optional local setup; detection never grants hook writes on its own. */
export function OnboardingWizard() {
  const hooks = signal<string[]>([]);
  effect(() => {
    const status = onboardingStatus();
    untracked(() => hooks.set(status?.tools.filter((tool) => tool.detected && tool.can_configure_hooks
      && !tool.hooks_configured && (tool.id === "claude-code" || tool.id === "codex")).map((tool) => tool.id) ?? []));
  });
  const submit = async (dismissOnly: boolean) => {
    try {
      const result = await applyOnboarding({ configure_hooks: dismissOnly ? [] : hooks(), ...(dismissOnly ? { dismiss_only: true } : {}) });
      if (result.ok && result.completed && result.errors.length === 0) {
        pushToast({ message: t(dismissOnly ? "onboarding.skipped" : "onboarding.complete"), kind: "success" });
      }
    } catch {
      // The store keeps the daemon/storage failure beside the setup actions.
    }
  };
  return <Dialog open={onboardingOpen()} title={t("onboarding.title")} description={t("onboarding.intro")}
    testID="onboarding-wizard" autoFocus={false} onClose={closeOnboarding}
    onOpenChange={({ open }) => { if (!open) closeOnboarding(); }}
    closeOnEscape={!onboardingApplying()} closeOnBackdropPress={!onboardingApplying()}
    class="w-[520px] max-h-full"
    footer={<>
      <Button label={t("onboarding.skip")} variant="ghost" size="sm" disabled={onboardingApplying()} onPress={() => void submit(true)} />
      <Button label={t("onboarding.start")} variant="primary" size="sm" loading={onboardingApplying()}
        disabled={onboardingLoading() || !onboardingStatus()} onPress={() => void submit(false)} />
    </>}>
    <Scroll class="min-h-0" style={{ maxHeight: Math.min(360, Math.max(144, windowSize().height - 230)) }} contentClass="gap-1" testID="onboarding-tools">
      <If when={onboardingLoading()} else={<Each of={onboardingStatus()?.tools ?? []} key={(tool) => tool.id}>{(tool) =>
        <View class="flex-row min-h-7 items-center gap-3 border-b border-border py-0.5" testID={`onboarding-tool-${tool().id}`}>
          <View class="flex-1 min-w-0">
            <If when={tool().can_configure_hooks && (tool().id === "claude-code" || tool().id === "codex")} else={
              <View class="flex-row items-center gap-2 py-1"><ToolIcon sourceId={tool().id} /><Text class="text-sm text-foreground">{tool().name}</Text></View>
            }>
              <CheckboxField label={tool().name} leading={<ToolIcon sourceId={tool().id} />}
                checked={tool().hooks_configured || hooks().includes(tool().id)} disabled={!tool().detected || tool().hooks_configured || onboardingApplying()}
                onChange={(checked) => hooks.update((ids) => checked ? [...new Set([...ids, tool().id])] : ids.filter((id) => id !== tool().id))} />
            </If>
          </View>
          <Text class={`text-xs ${tool().hooks_configured ? "text-status-ok" : "text-muted-foreground"}`}>
            {t(tool().hooks_configured ? "onboarding.hooks_active" : tool().detected ? "onboarding.detected" : "onboarding.not_found")}
          </Text>
        </View>
      }</Each>}>
        <Skeleton class="h-7" /><Skeleton class="h-7" /><Skeleton class="h-7" />
      </If>
    </Scroll>
    <Text class="text-xs text-muted-foreground">{t("onboarding.hooks_hint")}</Text>
    <If when={onboardingError()}><View class="gap-2">
      <Text role="alert" class="text-sm text-status-failed">{onboardingError()}</Text>
      <If when={!onboardingStatus()}><Button label={t("common.retry")} variant="outline" size="sm" loading={onboardingLoading()}
        onPress={() => void fetchOnboardingDetect()} /></If>
    </View></If>
  </Dialog>;
}
