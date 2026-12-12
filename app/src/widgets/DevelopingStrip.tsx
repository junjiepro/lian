import { Scroll as ScrollView, signal, Text, View, type ViewRef } from "nsh";
import { t } from "nsh/i18n";
import {
  developingTaskIds,
  getTaskSignal,
  invokeTaskAction,
  selectTask,
} from "../store/daemon";
import {
  Button,
  ContextMeter,
  Icon,
  motionBezier,
  motionDuration,
  prefersReducedMotion,
  resolveToolId,
  StatusDot,
  ToolIcon,
} from "../ui";

export interface DevelopingStripProps {
  onSelectTask?: (taskId: string) => void;
  onFocusTask?: (taskId: string) => void;
}

function DevelopingChip(props: { taskId: string }) {
  return <If when={getTaskSignal(props.taskId)?.()}>
    {(task) => <View class="flex-row items-center gap-1.5 min-w-0 max-w-44 overflow-hidden shrink">
      <ToolIcon toolId={resolveToolId(task().source_id, task().kind)} size="sm" />
      <Text class="flex-1 min-w-0 text-xs text-foreground-secondary line-clamp-1">
        {resolveToolId(task().source_id, task().kind) || task().source_id}{task().telemetry?.git_branch ? ` (${task().telemetry?.git_branch})` : ""}
      </Text>
    </View>}
  </If>;
}

function DevelopingRow(props: { taskId: string; onSelectTask?: (taskId: string) => void; onFocusTask?: (taskId: string) => void }) {
  return <If when={getTaskSignal(props.taskId)?.()}>
    {(task) => <View class="min-h-8 flex-row flex-wrap items-center gap-2 px-3 py-1">
      <ToolIcon toolId={resolveToolId(task().source_id, task().kind)} size="sm" />
      <View class="flex-1 min-w-0 gap-0.5">
        <Text class="text-sm text-foreground line-clamp-1">{task().title}</Text>
        <If when={task().telemetry?.current_tool}><Text class="font-mono text-xs text-muted-foreground line-clamp-1">{task().telemetry?.current_tool}</Text></If>
      </View>
      <If when={task().telemetry?.context_used_tokens != null && task().telemetry?.context_max_tokens != null && task().telemetry!.context_max_tokens! > 0}>
        <View class="w-28 shrink-0"><ContextMeter value={task().telemetry!.context_used_tokens! / task().telemetry!.context_max_tokens! * 100} /></View>
      </If>
      <Button label={t("actions.jump_to_terminal")} icon="terminal" size="xs" variant="ghost"
        onPress={() => props.onFocusTask ? props.onFocusTask(task().id) : invokeTaskAction(task().id, "focus")} />
      <Button label={t("common.inspect")} icon="eye" size="xs" variant="ghost"
        onPress={() => (props.onSelectTask ?? selectTask)(task().id)} />
    </View>}
  </If>;
}

/** Running work stays collapsed in a 32pt strip; each row reads only its own entity signal. */
export function DevelopingStrip(props: DevelopingStripProps) {
  const expanded = signal(false);
  let strip: ViewRef | undefined;
  const toggle = () => {
    if (!prefersReducedMotion()) strip?.animateLayout({ duration: motionDuration.layout, type: "bezier", bezier: Array.isArray(motionBezier) ? motionBezier : undefined });
    expanded.update((value) => !value);
  };
  return <View ref={(view) => { strip = view; }} class="shrink-0">
    <If when={expanded() && developingTaskIds().length > 0}>
      <ScrollView class="max-h-60 bg-muted border-t border-border" contentClass="py-1">
        <Each of={developingTaskIds()} key={(id) => id}>
          {(id) => <DevelopingRow taskId={id()} onSelectTask={props.onSelectTask} onFocusTask={props.onFocusTask} />}
        </Each>
      </ScrollView>
    </If>
    <View class="h-8 min-h-8 max-h-8 flex-row items-center gap-2 bg-muted border-t border-border px-3">
      <StatusDot status={developingTaskIds().length > 0 ? "running" : "idle"}
        active={developingTaskIds().length > 0 && !prefersReducedMotion()} />
      <Button variant="ghost" size="xs" class="flex-1 min-w-0 justify-start"
        accessibilityLabel={t("lightbox.show_developing")} accessibilityState={{ expanded: expanded() && developingTaskIds().length > 0 }}
        disabled={developingTaskIds().length === 0} onPress={toggle}>
        <Text class="shrink-0 text-xs text-foreground-secondary">
          {developingTaskIds().length > 0 ? t("lightbox.developing_count", { count: developingTaskIds().length })
            : `${t("lightbox.ready")} · ${t("lightbox.developing_count", { count: 0 })}`}
        </Text>
        <Each of={developingTaskIds().slice(0, 3)} key={(id) => id}>
          {(id) => <DevelopingChip taskId={id()} />}
        </Each>
        <If when={developingTaskIds().length > 0}><Icon name="chevron-down" size="sm" tone="muted-foreground" class={expanded() ? "rotate-180" : undefined} /></If>
      </Button>
    </View>
  </View>;
}
