import { Text, View } from "nsh";
import { t } from "nsh/i18n";
import {
  childTasksOf,
  formatRelativeTime,
  getSelectedTaskId,
  invokeTaskAction,
  isRemoteTask,
  nodeHostname,
  nowTick,
  selectTask,
} from "../store/daemon";
import type { MetricKv, TaskItem, ViewLevel } from "../store/types";
import {
  Button,
  ContextMeter,
  EvidenceWell,
  IconButton,
  ProofCard,
  resolveToolId,
  Separator,
  StatusBadge,
  StatusDot,
  statusTextClass,
  ToolIcon,
} from "../ui";

function metricToneClass(tone?: string): string {
  switch (tone) {
    case "ok": return "text-status-ok";
    case "warn": return "text-status-waiting";
    case "danger": return "text-status-failed";
    default: return "text-foreground";
  }
}

function MetricChip(props: { metric: MetricKv }) {
  return <View class="flex-row items-center gap-1 rounded-(--radius) bg-muted px-2 py-0.5">
    <Text class="text-xs text-muted-foreground">{props.metric.label}</Text>
    <Text class={`font-mono tabular-nums text-xs ${metricToneClass(props.metric.tone)}`}>
      {props.metric.value}{props.metric.unit ? ` ${props.metric.unit}` : ""}
    </Text>
  </View>;
}

function RemoteNodeChip(props: { task: TaskItem }) {
  const host = () => nodeHostname(props.task.node_id);
  return <If when={isRemoteTask(props.task) && Boolean(host())}>
    <View class="rounded-(--radius) bg-muted px-2 py-0.5">
      <Text class="text-xs text-foreground-secondary">@{host()}</Text>
    </View>
  </If>;
}

function TaskContext(props: { task: TaskItem }) {
  return <If when={props.task.telemetry?.context_used_tokens != null && props.task.telemetry?.context_max_tokens != null && props.task.telemetry!.context_max_tokens! > 0}>
    <View class="w-28 shrink-0"><ContextMeter value={props.task.telemetry!.context_used_tokens! / props.task.telemetry!.context_max_tokens! * 100} /></View>
  </If>;
}

function LinkedSessions(props: { task: TaskItem }) {
  const children = () => childTasksOf(props.task.id);
  return <If when={children().length > 0}>
    <Separator />
    <View class="gap-1">
      <Each of={children()} key={(child) => child.id}>
        {(child) => <View class="min-h-7 flex-row items-center gap-2">
          <ToolIcon toolId={resolveToolId(child().source_id, child().kind)} size="sm" />
          <StatusDot status={child().status} />
          <View class="flex-1 min-w-0 gap-0.5">
            <Text class="text-xs text-foreground line-clamp-1">{child().title}</Text>
            <Text class="text-xs text-muted-foreground line-clamp-1">{child().summary}</Text>
          </View>
          <Text class={`text-xs ${statusTextClass(child().status)}`}>{child().badge}</Text>
          <IconButton icon="eye" size="xs" accessibilityLabel={`${t("common.inspect")}: ${child().title}`} onPress={() => selectTask(child().id)} />
        </View>}
      </Each>
    </View>
  </If>;
}

/** Minimal badge control; the legacy task prop and selection behavior stay compatible. */
export function TaskBadgeCard(props: { task: TaskItem }) {
  return <Button selected={getSelectedTaskId() === props.task.id} variant="secondary" size="sm"
    accessibilityLabel={`${props.task.title}: ${props.task.badge}`} onPress={() => selectTask(props.task.id)}>
    <ToolIcon toolId={resolveToolId(props.task.source_id, props.task.kind)} size="sm" />
    <StatusDot status={props.task.status} />
    <Text class="text-xs text-foreground line-clamp-1">{props.task.title}</Text>
    <RemoteNodeChip task={props.task} />
    <Text class={`text-xs ${statusTextClass(props.task.status)}`}>{props.task.badge}</Text>
  </Button>;
}

/** Compact proof: authentic source, verdict and metrics without a second card frame. */
export function TaskCompactCard(props: { task: TaskItem }) {
  return <ProofCard selected={getSelectedTaskId() === props.task.id}
    accessibilityLabel={props.task.title}
    frameBar={<>
      <ToolIcon toolId={resolveToolId(props.task.source_id, props.task.kind)} size="sm" />
      <Text class="flex-1 min-w-0 font-mono text-xs text-muted-foreground line-clamp-1">{props.task.telemetry?.git_branch || props.task.source_id}</Text>
      <Text class="shrink-0 font-mono tabular-nums text-xs text-muted-foreground">{formatRelativeTime(props.task.updated_at, nowTick())}</Text>
      <TaskContext task={props.task} />
    </>}>
    <View class="flex-row items-center gap-2">
      <Button label={props.task.title} variant="ghost" size="xs" class="flex-1 min-w-0 justify-start"
        accessibilityLabel={`${t("common.inspect")}: ${props.task.title}`} onPress={() => selectTask(props.task.id)} />
      <RemoteNodeChip task={props.task} />
      <StatusBadge status={props.task.status} label={props.task.badge} />
    </View>
    <If when={props.task.summary}><Text class="text-sm text-foreground-secondary line-clamp-2">{props.task.summary}</Text></If>
    <If when={props.task.metrics.length > 0}><View class="flex-row flex-wrap items-center gap-2">
      <Each of={props.task.metrics.slice(0, 3)} key={(metric) => metric.label}>{(metric) => <MetricChip metric={metric()} />}</Each>
    </View></If>
    <LinkedSessions task={props.task} />
  </ProofCard>;
}

interface ProcessRow { pid: number; name: string; cpu_pct: number; mem_mb: number; }
function processRows(value: unknown): ProcessRow[] {
  if (!Array.isArray(value)) return [];
  return value.filter((row): row is ProcessRow => row !== null && typeof row === "object"
    && typeof row.pid === "number" && typeof row.name === "string"
    && typeof row.cpu_pct === "number" && typeof row.mem_mb === "number").slice(0, 6);
}

/** Detailed legacy task renderer, upgraded to the same Lightbox frame and evidence grammar. */
export function TaskDetailCard(props: { task: TaskItem }) {
  const processes = () => processRows(props.task.payload?.processes);
  const lines = () => Array.isArray(props.task.payload?.lines)
    ? props.task.payload.lines.filter((line): line is string => typeof line === "string").slice(0, 6) : [];
  return <ProofCard selected={getSelectedTaskId() === props.task.id} accessibilityLabel={props.task.title}
    frameBar={<>
      <ToolIcon toolId={resolveToolId(props.task.source_id, props.task.kind)} size="sm" />
      <Text class="flex-1 min-w-0 font-mono text-xs text-muted-foreground line-clamp-1">{props.task.telemetry?.git_branch || props.task.source_id}</Text>
      <Text class="shrink-0 font-mono tabular-nums text-xs text-muted-foreground">{formatRelativeTime(props.task.updated_at, nowTick())}</Text>
      <TaskContext task={props.task} />
    </>}>
    <View class="flex-row items-center gap-2">
      <Text role="header" class="flex-1 min-w-0 text-base font-semibold text-foreground line-clamp-2">{props.task.title}</Text>
      <RemoteNodeChip task={props.task} />
      <StatusBadge status={props.task.status} label={props.task.badge} />
      <IconButton icon="eye" size="sm" accessibilityLabel={t("common.inspect")} onPress={() => selectTask(props.task.id)} />
    </View>
    <If when={props.task.summary}><Text class="text-sm text-foreground-secondary line-clamp-3">{props.task.summary}</Text></If>
    <If when={props.task.metrics.length > 0}><View class="flex-row flex-wrap gap-2">
      <Each of={props.task.metrics} key={(metric) => metric.label}>{(metric) => <MetricChip metric={metric()} />}</Each>
    </View></If>
    <If when={processes().length > 0}><EvidenceWell class="gap-1">
      <View class="flex-row items-center gap-2">
        <Text class="flex-1 text-xs text-muted-foreground">{t("view.top_processes")}</Text>
        <Text class="w-14 text-xs text-muted-foreground text-right">{t("view.cpu")}</Text>
        <Text class="w-16 text-xs text-muted-foreground text-right">{t("view.mem")}</Text>
      </View>
      <Separator />
      <Each of={processes()} key={(process) => String(process.pid)}>
        {(process) => <View class="flex-row items-center gap-2">
          <Text class="flex-1 min-w-0 font-mono text-xs text-foreground-secondary line-clamp-1">{process().name} ({process().pid})</Text>
          <Text class="w-14 font-mono tabular-nums text-xs text-foreground text-right">{process().cpu_pct}%</Text>
          <Text class="w-16 font-mono tabular-nums text-xs text-muted-foreground text-right">{process().mem_mb}M</Text>
        </View>}
      </Each>
    </EvidenceWell></If>
    <If when={lines().length > 0}><EvidenceWell class="gap-1">
      <Each of={lines()} key={(line, index) => `${index}-${line}`}>
        {(line) => <Text class="select-text font-mono text-xs text-foreground-secondary line-clamp-1">{line().slice(0, 500)}</Text>}
      </Each>
    </EvidenceWell></If>
    <If when={props.task.actions.length > 0}>
      <Separator />
      <View class="flex-row flex-wrap items-center gap-2">
        <Each of={props.task.actions} key={(action) => action.id}>
          {(action) => <Button label={action().label} size="xs" variant={action().danger ? "danger" : "secondary"}
            onPress={() => invokeTaskAction(props.task.id, action().id)} />}
        </Each>
      </View>
    </If>
    <LinkedSessions task={props.task} />
  </ProofCard>;
}

/** Existing export now dispatches every visible level; hidden bindings draw no card. */
export function TaskViewByLevel(props: { task: TaskItem; level: ViewLevel }) {
  return <>
    <If when={props.level === "badge"}><TaskBadgeCard task={props.task} /></If>
    <If when={props.level === "compact"}><TaskCompactCard task={props.task} /></If>
    <If when={props.level === "detail"}><TaskDetailCard task={props.task} /></If>
  </>;
}
