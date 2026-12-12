import { effect, LayoutAnimation, Scroll, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";
import { t } from "nsh/i18n";
import {
  activeDecisionTaskIds, deliveredArtifacts, dismissTask, getTaskSignal, invokeTaskAction,
  openInspector, resolveDecision, runningCount, setDashboardOpen, setHudOpen,
} from "../store/daemon";
import { Button, Icon, IconButton, motionDuration, prefersReducedMotion, StatusDot, ToolIcon, pushToast } from "../ui";
import { archiveArtifactsWithUndo } from "../widgets/ArtifactCard";

/** Three-state, demand-mounted nonactivating lightbox companion. */
export function FloatingHud() {
  const expanded = signal(false);
  const firstDecision = () => getTaskSignal(activeDecisionTaskIds()[0] ?? "")?.();
  const primary = () => firstDecision()?.decision?.options.find((option) => option.primary) ?? firstDecision()?.decision?.options[0];
  const inspect = (id: string) => { openInspector(id); setDashboardOpen(true); };
  const toggle = () => {
    if (!prefersReducedMotion()) LayoutAnimation.configureNext(LayoutAnimation.create(motionDuration.layout, "easeOut", "opacity"));
    expanded.update((open) => !open);
  };
  effect(() => {
    const size = expanded() ? { width: 360, height: 320 }
      : activeDecisionTaskIds().length > 0 ? { width: 360, height: 88 } : { width: 148, height: 30 };
    Window.get("hud")?.setBounds({ size });
  });

  return <View class="flex-1 rounded-(--radius-lg) border border-sidebar-border bg-sidebar">
    <If when={!expanded()} else={<View class="flex-1 min-h-0">
      <View class="flex-row items-center justify-between gap-2 px-3 py-1.5 border-b border-sidebar-border" desktop={{ windowDrag: true }}>
        <Text class="text-sm font-medium text-sidebar-foreground">{t("app.name")}</Text>
        <View class="flex-row gap-1" desktop={{ windowDrag: false }}><IconButton icon="chevron-down" size="xs" accessibilityLabel="Collapse HUD" onPress={toggle} /><IconButton icon="x" size="xs" accessibilityLabel={t("hud.hide")} onPress={() => setHudOpen(false)} /></View>
      </View>
      <Scroll class="flex-1" contentClass="p-2 gap-2">
        <Each of={activeDecisionTaskIds().slice(0, 3)}>{(id) => <If when={getTaskSignal(id())?.()}>{(task) =>
          <View class="gap-2 rounded-(--radius) bg-status-waiting-soft p-2">
            <View class="flex-row items-center gap-2"><Icon name="alert-triangle" tone="status-waiting" /><ToolIcon sourceId={task().source_id} /><Text class="text-sm text-foreground flex-1 line-clamp-1">{task().decision?.question || task().summary || task().title}</Text></View>
            <View class="flex-row items-center gap-1"><Button label={task().title} size="xs" variant="ghost" onPress={() => inspect(task().id)} /><IconButton icon="terminal" size="xs" accessibilityLabel={`Jump to ${task().title}`} onPress={() => invokeTaskAction(task().id, "focus")} /><IconButton icon="x" size="xs" accessibilityLabel={`Dismiss ${task().title}`} onPress={() => dismissTask(task().id)} /></View>
          </View>
        }</If>}</Each>
        <Each of={deliveredArtifacts().slice(0, 3)} key={(artifact) => artifact.id}>{(artifact) =>
          <View class="flex-row items-center gap-2 bg-card rounded-(--radius) p-2">
            <ToolIcon sourceId={artifact().task.source_id} /><Button variant="ghost" size="xs" class="flex-1 min-w-0 justify-start" accessibilityLabel={artifact().title} onPress={() => inspect(artifact().task_id)}><Text class="text-sm text-foreground line-clamp-1">{artifact().title}</Text></Button>
            <IconButton icon="terminal" size="xs" accessibilityLabel={`Jump to ${artifact().title}`} onPress={() => invokeTaskAction(artifact().task_id, "focus")} /><IconButton icon="archive" size="xs" accessibilityLabel={`Archive ${artifact().title}`} onPress={() => void archiveArtifactsWithUndo([artifact().id])} />
          </View>
        }</Each>
        <If when={activeDecisionTaskIds().length === 0 && deliveredArtifacts().length === 0}><Text class="text-sm text-sidebar-muted">{runningCount() > 0 ? t("lightbox.developing_count", { count: runningCount() }) : t("lightbox.ready")}</Text></If>
      </Scroll>
      <Button label={t("hud.board")} size="xs" variant="ghost" onPress={() => setDashboardOpen(true)} />
    </View>}>
      <If when={firstDecision()} else={<Button variant="ghost" size="xs" accessibilityLabel="Expand Floating HUD" class="flex-1 px-2 hover:bg-sidebar-hover active:bg-sidebar-selected" onPress={toggle}>
        <StatusDot status={runningCount() > 0 ? "running" : "idle"} active={runningCount() > 0} />
        <Text class="text-xs text-sidebar-foreground">{runningCount() > 0 ? t("lightbox.developing_count", { count: runningCount() }) : t("lightbox.ready")}</Text>
      </Button>}>
        {(task) => <View class="flex-1 gap-1.5 rounded-(--radius-lg) bg-status-waiting-soft px-2 py-1.5">
          <View class="flex-row items-center gap-2"><Icon name="alert-triangle" tone="status-waiting" /><ToolIcon sourceId={task().source_id} /><Text class="flex-1 text-sm text-foreground line-clamp-1">{task().decision?.question || task().summary || task().title}</Text><IconButton icon="chevron-down" size="xs" accessibilityLabel="Expand HUD decisions" onPress={toggle} /></View>
          <View class="flex-row items-center gap-1.5">
            <Button label={primary()?.label ?? t("artifact.open")} size="xs" variant="primary" onPress={() => {
              const option = primary();
              if (task().decision && option) void resolveDecision(task().decision!.id, option.id)
                .then((result) => { if (!result.ok) pushToast({ message: result.message, kind: "error" }); })
                .catch((error) => pushToast({ message: String(error), kind: "error" }));
              else inspect(task().id);
            }} />
            <Button label="Jump" icon="terminal" size="xs" variant="ghost" onPress={() => invokeTaskAction(task().id, "focus")} />
            <Button label="Dismiss" icon="x" size="xs" variant="ghost" onPress={() => dismissTask(task().id)} />
          </View>
        </View>}
      </If>
    </If>
  </View>;
}
