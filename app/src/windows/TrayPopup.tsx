import { Scroll, Text, View } from "nsh";
import { t } from "nsh/i18n";
import {
  activeDecisionTaskIds, deliveredArtifacts, getTaskSignal, isHudOpen, openInspector,
  refreshAllSources, runningCount, setDashboardOpen, setTrayPopupOpen, toggleHud, waitingCount,
} from "../store/daemon";
import { Button, EmptyState, IconButton, StatusBadge, StatusDot, ToolIcon } from "../ui";

/** A bounded, outcome-first tray feed. Closed popup has no reactive children. */
export function TrayPopup() {
  const inspect = (id: string) => { openInspector(id); setTrayPopupOpen(false); setDashboardOpen(true); };
  return <View class="flex-1 min-h-0 rounded-(--radius) border border-border bg-popover">
    <View class="flex-row items-center justify-between gap-2 border-b border-border px-3 py-2">
      <Text class="text-sm font-semibold text-popover-foreground">{t("app.name")}</Text>
      <If when={waitingCount() > 0}><StatusBadge status="waiting_input" label={t("status.waiting_short", { count: waitingCount() })} /></If>
      <IconButton icon="refresh-cw" size="xs" accessibilityLabel={t("dashboard.refresh")} onPress={refreshAllSources} />
    </View>
    <Scroll class="flex-1" contentClass="p-3 gap-2">
      <Each of={activeDecisionTaskIds().slice(0, 4)}>{(id) => <If when={getTaskSignal(id())?.()}>{(task) =>
        <Button variant="ghost" size="sm" accessibilityLabel={task().title} onPress={() => inspect(task().id)} class="justify-start">
          <ToolIcon sourceId={task().source_id} /><View class="flex-1 min-w-0 gap-1"><Text class="text-sm text-popover-foreground line-clamp-1">{task().title}</Text><Text class="text-xs text-muted-foreground line-clamp-1">{task().decision?.question || task().summary}</Text></View><StatusDot status="waiting_input" />
        </Button>
      }</If>}</Each>
      <Each of={deliveredArtifacts().slice(0, 4)} key={(artifact) => artifact.id}>{(artifact) =>
        <Button variant="ghost" size="sm" accessibilityLabel={artifact().title} onPress={() => inspect(artifact().task_id)} class="justify-start">
          <ToolIcon sourceId={artifact().task.source_id} /><View class="flex-1 min-w-0 gap-1"><Text class="text-sm text-popover-foreground line-clamp-1">{artifact().title}</Text><Text class="text-xs text-muted-foreground line-clamp-1">{artifact().summary}</Text></View><StatusDot status="succeeded" />
        </Button>
      }</Each>
      <If when={activeDecisionTaskIds().length === 0 && deliveredArtifacts().length === 0}><EmptyState title={t("lightbox.ready")} instruction={t("lightbox.empty_instruction")} /></If>
    </Scroll>
    <View class="flex-row items-center gap-2 border-t border-border px-3 py-2"><StatusDot status={runningCount() > 0 ? "running" : "idle"} /><Text class="text-xs text-muted-foreground">{t("lightbox.developing_count", { count: runningCount() })}</Text></View>
    <View class="flex-row justify-between gap-2 border-t border-border p-3">
      <Button label={isHudOpen() ? t("tray.hide_float_hud") : t("tray.show_float_hud")} icon="monitor" size="sm" onPress={() => { toggleHud(); setTrayPopupOpen(false); }} />
      <Button label={t("tray.open_dashboard")} size="sm" onPress={() => { setTrayPopupOpen(false); setDashboardOpen(true); }} />
    </View>
  </View>;
}
