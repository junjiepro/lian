import { effect, LayoutAnimation, Scroll, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";
import { t } from "nsh/i18n";
import {
  activeDecisionTaskIds, archiveArtifact, deliveredArtifacts, dismissTask, getActionFeedback, getTaskSignal, invokeTaskAction,
  openInspector, resolveDecision, runningCount, setDashboardOpen, setHudOpen,
} from "../store/daemon";
import { Button, Icon, IconButton, motionDuration, prefersReducedMotion, StatusDot, ToolIcon } from "../ui";

/** Three-state, demand-mounted nonactivating lightbox companion. */
export function FloatingHud() {
  const expanded = signal(false);
  const resolving = signal<Record<string, string>>({});
  const archiving = signal<string | null>(null);
  const undoing = signal(false);
  const feedback = signal<{ message: string; kind: "info" | "success" | "error" } | null>(null);
  const archived = signal<{ id: string; title: string } | null>(null);
  const firstDecision = () => getTaskSignal(activeDecisionTaskIds()[0] ?? "")?.();
  const primary = () => firstDecision()?.decision?.options.find((option) => option.primary) ?? firstDecision()?.decision?.options[0];
  const inspect = (id: string) => { openInspector(id); setDashboardOpen(true); };
  const toggle = () => {
    if (!prefersReducedMotion()) LayoutAnimation.configureNext(LayoutAnimation.create(motionDuration.layout, "easeOut", "opacity"));
    expanded.update((open) => !open);
  };
  // WS action results need a surface here too: Dashboard's ToastHost may not exist.
  effect(() => {
    const result = getActionFeedback();
    if (result) feedback.set({ message: result.message, kind: result.ok ? "success" : "error" });
  });
  effect(() => {
    const banner = feedback() !== null || archived() !== null;
    const size = expanded() ? { width: 360, height: 320 }
      : activeDecisionTaskIds().length > 0 ? { width: 360, height: 88 } : { width: banner ? 360 : 148, height: 30 };
    // Native utility-window bounds; reserve room even if the last decision disappears.
    Window.get("hud")?.setBounds({ size: { ...size, height: size.height + (banner ? 96 : 0) } });
  });
  const resolvePrimary = async () => {
    const task = firstDecision();
    if (!task) return;
    const prompt = task.decision;
    const option = primary();
    if (!prompt || !option) { inspect(task.id); return; }
    if (resolving()[prompt.id]) return;
    resolving.update((pending) => ({ ...pending, [prompt.id]: option.id }));
    try {
      const result = await resolveDecision(prompt.id, option.id);
      if (!result.ok) feedback.set({ message: result.message, kind: "error" });
    } catch (error) {
      feedback.set({ message: t("decision.approve_failed", { cause: String(error) }), kind: "error" });
    } finally {
      resolving.update((pending) => { const next = { ...pending }; delete next[prompt.id]; return next; });
    }
  };
  const archive = async (id: string, title: string) => {
    if (archiving() || undoing()) return;
    archiving.set(id);
    try {
      const result = await archiveArtifact(id);
      if (!result.ok) throw new Error(t("artifact.archive"));
      archived.set({ id, title });
      feedback.set({ message: t("artifact.archived"), kind: "info" });
    } catch (error) {
      feedback.set({ message: `${t("artifact.archive")}: ${String(error)}`, kind: "error" });
    } finally { archiving.set(null); }
  };
  const undoArchive = async () => {
    const previous = archived();
    if (!previous || undoing() || archiving()) return;
    undoing.set(true);
    try {
      const result = await archiveArtifact(previous.id, false);
      if (!result.ok) throw new Error(t("common.undo"));
      archived.set(null);
      feedback.set(null);
    } catch (error) {
      feedback.set({ message: `${t("common.undo")}: ${String(error)}`, kind: "error" });
    } finally { undoing.set(false); }
  };

  return <View class="flex-1 rounded-(--radius-lg) border border-sidebar-border bg-sidebar">
    <If when={!expanded()} else={<View class="flex-1 min-h-0">
      <View class="flex-row items-center justify-between gap-2 px-3 py-1.5 border-b border-sidebar-border" desktop={{ windowDrag: true }}>
        <Text class="text-sm font-medium text-sidebar-foreground">{t("app.name")}</Text>
        <View class="flex-row gap-1" desktop={{ windowDrag: false }}><IconButton icon="chevron-down" size="xs" surface="sidebar" accessibilityLabel={t("hud.collapse")} onPress={toggle} /><IconButton icon="x" size="xs" surface="sidebar" accessibilityLabel={t("hud.hide")} onPress={() => setHudOpen(false)} /></View>
      </View>
      <Scroll class="flex-1" contentClass="p-2 gap-2">
        <Each of={activeDecisionTaskIds().slice(0, 3)}>{(id) => <If when={getTaskSignal(id())?.()}>{(task) =>
          <View class="gap-2 rounded-(--radius) bg-status-waiting-soft p-2">
            <View class="flex-row items-center gap-2"><Icon name="alert-triangle" tone="status-waiting" /><ToolIcon sourceId={task().source_id} /><Text class="text-sm text-foreground flex-1 line-clamp-1">{task().decision?.question || task().summary || task().title}</Text></View>
            <View class="flex-row items-center gap-1"><Button label={task().title} size="xs" variant="ghost" onPress={() => inspect(task().id)} /><IconButton icon="terminal" size="xs" accessibilityLabel={`${t("hud.jump")} · ${task().title}`} onPress={() => invokeTaskAction(task().id, "focus")} /><IconButton icon="x" size="xs" accessibilityLabel={`${t("hud.dismiss")} · ${task().title}`} onPress={() => dismissTask(task().id)} /></View>
          </View>
        }</If>}</Each>
        <Each of={deliveredArtifacts().slice(0, 3)} key={(artifact) => artifact.id}>{(artifact) =>
          <View class="flex-row items-center gap-2 bg-card rounded-(--radius) p-2">
            <ToolIcon sourceId={artifact().task.source_id} /><Button variant="ghost" size="xs" class="flex-1 min-w-0 justify-start" accessibilityLabel={artifact().title} onPress={() => inspect(artifact().task_id)}><Text class="text-sm text-foreground line-clamp-1">{artifact().title}</Text></Button>
            <IconButton icon="terminal" size="xs" accessibilityLabel={`${t("hud.jump")} · ${artifact().title}`} onPress={() => invokeTaskAction(artifact().task_id, "focus")} /><IconButton icon="archive" size="xs" accessibilityLabel={`${t("artifact.archive")} · ${artifact().title}`} disabled={archiving() !== null || undoing()} loading={archiving() === artifact().id} onPress={() => void archive(artifact().id, artifact().title)} />
          </View>
        }</Each>
        <If when={activeDecisionTaskIds().length === 0 && deliveredArtifacts().length === 0}><Text class="text-sm text-sidebar-muted">{runningCount() > 0 ? t("lightbox.developing_count", { count: runningCount() }) : t("lightbox.ready")}</Text></If>
      </Scroll>
      <Button label={t("hud.board")} size="xs" variant="ghost" surface="sidebar" onPress={() => setDashboardOpen(true)} />
    </View>}>
      <If when={firstDecision()} else={<Button variant="ghost" size="xs" surface="sidebar" accessibilityLabel={t("hud.expand")} class="flex-1 px-2" onPress={toggle}>
        <StatusDot status={runningCount() > 0 ? "running" : "idle"} active={runningCount() > 0} />
        <Text class="text-xs text-sidebar-foreground">{runningCount() > 0 ? t("lightbox.developing_count", { count: runningCount() }) : t("lightbox.ready")}</Text>
      </Button>}>
        {(task) => <View class="flex-1 gap-1.5 rounded-(--radius-lg) bg-status-waiting-soft px-2 py-1.5">
          <View class="flex-row items-center gap-2"><Icon name="alert-triangle" tone="status-waiting" /><ToolIcon sourceId={task().source_id} /><Text class="flex-1 text-sm text-foreground line-clamp-1">{task().decision?.question || task().summary || task().title}</Text><IconButton icon="chevron-down" size="xs" accessibilityLabel={t("hud.expand_decisions")} onPress={toggle} /></View>
          <View class="flex-row items-center gap-1.5">
            <Button label={primary()?.label ?? t("artifact.open")} size="xs" variant={primary()?.danger ? "danger" : "primary"}
              loading={!!resolving()[task().decision?.id ?? ""]} onPress={() => void resolvePrimary()} />
            <Button label={t("hud.jump")} icon="terminal" size="xs" variant="ghost" onPress={() => invokeTaskAction(task().id, "focus")} />
            <Button label={t("hud.dismiss")} icon="x" size="xs" variant="ghost" onPress={() => dismissTask(task().id)} />
          </View>
        </View>}
      </If>
    </If>
    <If when={feedback() || archived()}>
      <View testID="hud-feedback" class="shrink-0 gap-1.5 border-t border-border bg-popover px-3 py-2">
        <View class="flex-row items-center gap-2">
          <Icon name={feedback()?.kind === "error" ? "alert-triangle" : feedback()?.kind === "success" ? "check" : "archive"}
            size="sm" tone={feedback()?.kind === "error" ? "status-failed" : "muted-foreground"} />
          <Text role={feedback()?.kind === "error" ? "alert" : undefined} class="flex-1 min-w-0 text-xs text-popover-foreground line-clamp-3">{feedback()?.message ?? t("artifact.archived")}</Text>
          <IconButton icon="x" size="xs" accessibilityLabel={t("hud.dismiss")} disabled={undoing()}
            onPress={() => { feedback.set(null); archived.set(null); }} />
        </View>
        <If when={archived()}>{(previous) => <View class="flex-row items-center gap-2">
          <Text class="flex-1 min-w-0 text-xs text-muted-foreground line-clamp-1">{previous().title}</Text>
          <Button label={t("common.undo")} variant="outline" size="xs" loading={undoing()} disabled={archiving() !== null} onPress={() => void undoArchive()} />
        </View>}</If>
      </View>
    </If>
  </View>;
}
