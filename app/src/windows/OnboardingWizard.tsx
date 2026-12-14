import { computed, effect, Scroll, signal, Text, untracked, View, windowSize } from "nsh";
import { t } from "nsh/i18n";
import {
  allSources, applyOnboarding, closeOnboarding, emitSampleProof, fetchOnboardingDetect, isRemoteTask, onboardingApplying, onboardingError,
  onboardingLoading, onboardingOpen, onboardingStatus, tasks,
} from "../store/daemon";
import { Button, CheckboxField, Dialog, Skeleton, ToolIcon } from "../ui";
import { ArtifactCard, isInferredArtifact } from "../widgets/ArtifactCard";

/** Configuration is not receipt: stages derive from persisted live tasks and grounded proofs. */
export function OnboardingWizard() {
  const hooks = signal<string[]>([]);
  const sampling = signal(false);
  const sampleError = signal<string | null>(null);
  effect(() => {
    const status = onboardingStatus();
    untracked(() => hooks.set(status?.tools.filter((tool) => tool.detected && tool.can_configure_hooks
      && !tool.hooks_configured && (tool.id === "claude-code" || tool.id === "codex")).map((tool) => tool.id) ?? []));
  });
  const detectedToolsCount = computed(() => onboardingStatus()?.tools.filter((tool) => tool.detected).length ?? 0);
  const selectedHooks = computed(() => onboardingStatus()?.tools.filter((tool) => tool.detected && tool.can_configure_hooks
    && hooks().includes(tool.id) && (tool.id === "claude-code" || tool.id === "codex")).map((tool) => tool.id) ?? []);
  const noToolsDetected = () => !!onboardingStatus() && detectedToolsCount() === 0;
  const localEvents = computed(() => tasks().filter((task) => !isRemoteTask(task) && task.source_id !== "onboarding.sample"));
  const matchesTool = (id: string, sourceId: string, kind: string) => kind.replace(/_/g, "-") === id
    || sourceId.replace(/_/g, "-") === id || sourceId.replace(/_/g, "-").startsWith(`${id}:`) || sourceId.startsWith(`cli.${id}-`);
  const toolEvents = (id: string) => localEvents().filter((task) => matchesTool(id, task.source_id, task.kind));
  const configured = (id: string, hooksConfigured: boolean, supportsHooks: boolean) => supportsHooks ? hooksConfigured
    : allSources().some((source) => source.enabled && matchesTool(id, source.id, source.kind));
  const proofReceived = (id: string) => toolEvents(id).some((task) => task.artifacts?.some((artifact) => !artifact.archived && !isInferredArtifact(artifact)));
  const sample = computed(() => tasks().find((task) => task.id === "onboarding:sample-proof" && !isRemoteTask(task)));
  const busy = () => onboardingApplying() || sampling();
  const submit = async (dismissOnly: boolean, configureHooks = selectedHooks()) => {
    try { await applyOnboarding({ configure_hooks: dismissOnly ? [] : configureHooks, ...(dismissOnly ? { dismiss_only: true } : {}) }); }
    catch { /* The store keeps the daemon/storage failure beside the setup actions. */ }
  };
  const verify = async () => {
    if (busy()) return;
    sampling.set(true); sampleError.set(null);
    try { await emitSampleProof(); } catch (error) { sampleError.set(error instanceof Error ? error.message : String(error)); }
    finally { sampling.set(false); }
  };
  return <Dialog open={onboardingOpen()} title={t("onboarding.title")} description={t("onboarding.intro")}
    testID="onboarding-wizard" autoFocus={false} onClose={() => { if (!sampling()) closeOnboarding(); }}
    onOpenChange={({ open }) => { if (!open && !sampling()) closeOnboarding(); }}
    closeOnEscape={!busy()} closeOnBackdropPress={!busy()} class="w-[560px] max-h-full"
    footer={<>
      <Button label={t("onboarding.emit_sample")} icon="check" size="sm" variant="outline" loading={sampling()} disabled={onboardingApplying()} onPress={() => void verify()} />
      <Button label={t("onboarding.skip")} variant="ghost" size="sm" disabled={busy()} onPress={() => void submit(true)} />
      <Button label={t(selectedHooks().length ? "onboarding.start" : onboardingStatus()?.tools.some((tool) => tool.hooks_configured) || sample() ? "onboarding.continue" : "onboarding.continue_without")}
        variant="primary" size="sm" loading={onboardingApplying()} disabled={onboardingLoading() || !onboardingStatus() || sampling()} onPress={() => void submit(false)} />
    </>}>
    <Scroll class="min-h-0" style={{ maxHeight: Math.min(400, Math.max(144, windowSize().height - 230)) }} contentClass="gap-3" testID="onboarding-tools">
      <Text class="text-xs text-muted-foreground">{t("onboarding.stages_hint")}</Text>
      <View class="gap-2" testID="onboarding-verification">
        <Text class="text-xs text-muted-foreground">{t("onboarding.sample_hint")}</Text>
        <If when={sample()}>{(task) => <>
          <Text class="text-xs text-status-ok">{t("onboarding.sample_received")}</Text>
          <Each of={task().artifacts?.filter((artifact) => !artifact.archived && !isInferredArtifact(artifact)) ?? []} key={(artifact) => artifact.id}>
            {(artifact) => <ArtifactCard artifact={artifact()} task={task()} compact />}
          </Each>
        </>}</If>
        <If when={sampleError()}><Text role="alert" class="text-sm text-status-failed">{sampleError()}</Text></If>
      </View>
      <If when={!onboardingLoading() && noToolsDetected()}>
        <View class="gap-2 rounded-(--radius) border border-border bg-muted p-3" testID="onboarding-no-tools">
          <Text role="header" class="text-sm font-medium text-foreground">{t("onboarding.no_tools_title")}</Text>
          <Text class="text-sm text-muted-foreground">{t("onboarding.no_tools_hint")}</Text>
          <Button label={t("onboarding.retry")} icon="refresh-cw" variant="outline" size="sm" disabled={busy()} onPress={() => void fetchOnboardingDetect()} />
        </View>
      </If>
      <If when={onboardingLoading()} else={<Each of={noToolsDetected() ? [] : onboardingStatus()?.tools ?? []} key={(tool) => tool.id}>{(tool) =>
        <View class="gap-1.5 border-b border-border pb-3" testID={`onboarding-tool-${tool().id}`}>
          <View class="flex-row flex-wrap items-center gap-2">
            <View class="flex-1 min-w-0">
              <If when={tool().can_configure_hooks && (tool().id === "claude-code" || tool().id === "codex")} else={
                <View class="flex-row items-center gap-2 py-1"><ToolIcon sourceId={tool().id} /><Text class="text-sm text-foreground">{tool().name}</Text></View>
              }>
                <CheckboxField label={tool().name} leading={<ToolIcon sourceId={tool().id} />} checked={hooks().includes(tool().id)} disabled={!tool().detected || busy()}
                  onChange={(checked) => hooks.update((ids) => checked ? [...new Set([...ids, tool().id])] : ids.filter((id) => id !== tool().id))} />
              </If>
            </View>
            <Text class="text-xs text-muted-foreground">{t(tool().detected ? "onboarding.detected" : "onboarding.not_found")}</Text>
            <If when={tool().hooks_configured && tool().can_configure_hooks}>
              <Button label={t("onboarding.repair")} icon="refresh-cw" variant="outline" size="xs" disabled={busy() || !tool().detected}
                onPress={() => void submit(false, [tool().id])} />
            </If>
          </View>
          <View class="gap-0.5" testID={`onboarding-stages-${tool().id}`}>
            <Text class={`text-xs ${configured(tool().id, tool().hooks_configured, tool().can_configure_hooks) ? "text-status-ok" : "text-muted-foreground"}`}>1. {t("onboarding.configured")} · {t(configured(tool().id, tool().hooks_configured, tool().can_configure_hooks) ? "onboarding.verified" : "onboarding.pending")}</Text>
            <Text class={`text-xs ${toolEvents(tool().id).length ? "text-status-ok" : "text-muted-foreground"}`}>2. {t("onboarding.receiving_events")} · {t(toolEvents(tool().id).length ? "onboarding.verified" : "onboarding.pending")}</Text>
            <Text class={`text-xs ${proofReceived(tool().id) ? "text-status-ok" : "text-muted-foreground"}`}>3. {t("onboarding.first_proof")} · {t(proofReceived(tool().id) ? "onboarding.verified" : "onboarding.pending")}</Text>
          </View>
        </View>
      }</Each>}><Skeleton class="h-7" /><Skeleton class="h-7" /><Skeleton class="h-7" /></If>
      <Text class="text-xs text-muted-foreground">{t("onboarding.hooks_hint")}</Text>
      <If when={onboardingError()}><View class="gap-2">
        <Text role="alert" class="text-sm text-status-failed">{onboardingError()}</Text>
        <If when={!onboardingStatus()}><Button label={t("onboarding.retry")} variant="outline" size="sm" loading={onboardingLoading()} onPress={() => void fetchOnboardingDetect()} /></If>
      </View></If>
    </Scroll>
  </Dialog>;
}
