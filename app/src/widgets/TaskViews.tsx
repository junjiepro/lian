import { Text, View } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { t } from "nsh/i18n";
import {
  childTasksOf,
  formatRelativeTime,
  getSelectedTaskId,
  invokeTaskAction,
  isRemoteTask,
  nodeHostname,
  selectTask,
} from "../store/daemon";
import type { MetricKv, TaskItem, ViewLevel } from "../store/types";
import { Button } from "../ui/Button";
import { StatusBadge, StatusDot, statusPillClass, statusTextClass } from "../ui/StatusBadge";

function metricToneClass(tone?: string): string {
  switch (tone) {
    case "ok":
      return "text-status-ok";
    case "warn":
      return "text-status-waiting";
    case "danger":
      return "text-status-failed";
    default:
      return "text-foreground";
  }
}

function MetricChip(props: { metric: MetricKv }) {
  return (
    <View class="flex-row items-center gap-1 rounded-(--radius) bg-muted px-2 py-0.5">
      <Text class="text-xs text-muted-foreground">{props.metric.label}</Text>
      <Text class={`text-xs font-semibold ${metricToneClass(props.metric.tone)}`}>
        {props.metric.value}
        {props.metric.unit ? ` ${props.metric.unit}` : ""}
      </Text>
    </View>
  );
}

function RemoteNodeChip(props: { task: TaskItem }) {
  const host = () => nodeHostname(props.task.node_id);
  return (
    <If when={isRemoteTask(props.task) && Boolean(host())}>
      <View class="rounded-full bg-accent px-2 py-0.5">
        <Text class="text-xs font-medium text-accent-foreground">@{host()}</Text>
      </View>
    </If>
  );
}

/** Minimal Badge pill (ViewLevel = "badge") */
export function TaskBadgeCard(props: { task: TaskItem }) {
  const isSelected = () => getSelectedTaskId() === props.task.id;
  return (
    <BaseButton
      selected={isSelected()}
      onPress={() => selectTask(props.task.id)}
      class={`flex-row items-center gap-2 rounded-full border px-3 py-1.5 bg-card hover:bg-accent/50 selected:border-primary ${
        props.task.status === "waiting_input" ? "border-status-waiting/50" : "border-border"
      }`}
    >
      <StatusDot status={props.task.status} />
      <Text class="text-xs font-medium text-foreground">{props.task.title}</Text>
      <RemoteNodeChip task={props.task} />
      <Text class={`text-xs font-semibold ${statusTextClass(props.task.status)}`}>
        {props.task.badge}
      </Text>
    </BaseButton>
  );
}

/** Compact summary card (ViewLevel = "compact") */
export function TaskCompactCard(props: { task: TaskItem }) {
  const isSelected = () => getSelectedTaskId() === props.task.id;
  const children = () => childTasksOf(props.task.id);
  const topMetrics = () => props.task.metrics.slice(0, 3);

  return (
    <BaseButton
      selected={isSelected()}
      onPress={() => selectTask(props.task.id)}
      class={`flex-col gap-1.5 rounded-(--radius) border p-3 bg-card hover:bg-accent/40 selected:border-primary ${
        props.task.status === "waiting_input"
          ? "border-status-waiting/60"
          : props.task.status === "failed"
            ? "border-status-failed/60"
            : "border-border"
      }`}
    >
      <View class="flex-row items-center justify-between gap-2">
        <View class="flex-row items-center gap-2 flex-1">
          <StatusDot status={props.task.status} size="md" />
          <Text class="text-sm font-semibold text-foreground flex-1 line-clamp-1">
            {props.task.title}
          </Text>
          <RemoteNodeChip task={props.task} />
        </View>
        <StatusBadge status={props.task.status} label={props.task.badge} />
      </View>

      <If when={props.task.summary.length > 0}>
        <Text class="text-xs text-muted-foreground line-clamp-2">
          {props.task.summary}
        </Text>
      </If>

      <If when={topMetrics().length > 0}>
        <View class="flex-row flex-wrap items-center gap-1.5 pt-0.5">
          <Each of={topMetrics()} key={(m) => m.label}>
            {(m) => <MetricChip metric={m()} />}
          </Each>
        </View>
      </If>

      <If when={children().length > 0}>
        <View class="flex-col gap-1 pt-1 border-t border-border">
          <Each of={children()} key={(c) => c.id}>
            {(child) => (
              <View class="flex-row items-center justify-between gap-2 pl-2">
                <View class="flex-row items-center gap-1.5 flex-1">
                  <StatusDot status={child().status} />
                  <Text class="text-xs text-foreground line-clamp-1">
                    {child().title}
                  </Text>
                </View>
                <Text class={`text-xs ${statusTextClass(child().status)}`}>{child().badge}</Text>
              </View>
            )}
          </Each>
        </View>
      </If>
    </BaseButton>
  );
}

interface ProcessRow {
  pid: number;
  name: string;
  cpu_pct: number;
  mem_mb: number;
}

/** Rich detailed card (ViewLevel = "detail") */
export function TaskDetailCard(props: { task: TaskItem }) {
  const isSelected = () => getSelectedTaskId() === props.task.id;
  const children = () => childTasksOf(props.task.id);
  const processes = (): ProcessRow[] => {
    const raw = props.task.payload?.processes;
    return Array.isArray(raw) ? (raw as ProcessRow[]).slice(0, 6) : [];
  };
  const lines = (): string[] => {
    const raw = props.task.payload?.lines;
    return Array.isArray(raw) ? (raw as string[]).slice(0, 6) : [];
  };

  return (
    <View
      class={`flex-col gap-2 rounded-(--radius) border p-3.5 bg-card ${
        isSelected()
          ? "border-primary"
          : props.task.status === "waiting_input"
            ? "border-status-waiting/65"
            : props.task.status === "failed"
              ? "border-status-failed/65"
              : "border-border"
      }`}
    >
      <BaseButton
        onPress={() => selectTask(props.task.id)}
        class="flex-row items-center justify-between gap-2 hover:opacity-90"
      >
        <View class="flex-row items-center gap-2 flex-1">
          <StatusDot status={props.task.status} size="md" />
          <View class="flex-col flex-1">
            <View class="flex-row items-center gap-2">
              <Text class="text-sm font-semibold text-foreground line-clamp-1">
                {props.task.title}
              </Text>
              <RemoteNodeChip task={props.task} />
            </View>
            <Text class="text-xs text-muted-foreground">
              {props.task.source_id} · {formatRelativeTime(props.task.updated_at)}
            </Text>
          </View>
        </View>
        <StatusBadge status={props.task.status} label={props.task.badge} />
      </BaseButton>

      <If when={props.task.summary.length > 0}>
        <Text class="text-xs text-foreground line-clamp-3">
          {props.task.summary}
        </Text>
      </If>

      <If when={props.task.metrics.length > 0}>
        <View class="flex-row flex-wrap gap-2">
          <Each of={props.task.metrics} key={(m) => m.label}>
            {(m) => (
              <View class="flex-col rounded-(--radius) bg-muted px-2.5 py-1.5 min-w-20">
                <Text class="text-xs text-muted-foreground">{m().label}</Text>
                <Text class={`text-sm font-semibold ${metricToneClass(m().tone)}`}>
                  {m().value}
                  {m().unit ? ` ${m().unit}` : ""}
                </Text>
              </View>
            )}
          </Each>
        </View>
      </If>

      <If when={props.task.actions.length > 0}>
        <View class="flex-row flex-wrap items-center gap-1.5 pt-1">
          <Each of={props.task.actions} key={(a) => a.id}>
            {(act) => (
              <Button
                label={act().label}
                size="xs"
                variant={act().danger ? "danger" : "secondary"}
                onPress={() => invokeTaskAction(props.task.id, act().id)}
              />
            )}
          </Each>
        </View>
      </If>

      <If when={processes().length > 0}>
        <View class="flex-col gap-1 rounded-(--radius) bg-muted/60 p-2 border border-border">
          <View class="flex-row items-center justify-between pb-1 border-b border-border">
            <Text class="text-xs font-semibold text-muted-foreground flex-1">
              {t("view.top_processes")}
            </Text>
            <Text class="text-xs font-semibold text-muted-foreground w-14 text-right">
              {t("view.cpu")}
            </Text>
            <Text class="text-xs font-semibold text-muted-foreground w-16 text-right">
              {t("view.mem")}
            </Text>
          </View>
          <Each of={processes()} key={(p) => String(p.pid)}>
            {(p) => (
              <View class="flex-row items-center justify-between">
                <Text class="text-xs text-foreground flex-1 line-clamp-1">
                  {p().name} ({p().pid})
                </Text>
                <Text class="text-xs text-foreground w-14 text-right">{p().cpu_pct}%</Text>
                <Text class="text-xs text-muted-foreground w-16 text-right">{p().mem_mb}M</Text>
              </View>
            )}
          </Each>
        </View>
      </If>

      <If when={lines().length > 0}>
        <View class="flex-col gap-0.5 rounded-(--radius) bg-muted/60 p-2 border border-border">
          <Each of={lines()} key={(l, i) => `${i}-${l}`}>
            {(line) => (
              <Text class="text-xs text-muted-foreground line-clamp-1">
                {line()}
              </Text>
            )}
          </Each>
        </View>
      </If>

      <If when={children().length > 0}>
        <View class="flex-col gap-1.5 pt-2 border-t border-border">
          <Text class="text-xs font-semibold text-muted-foreground">
            {t("view.linked_sessions")}
          </Text>
          <Each of={children()} key={(c) => c.id}>
            {(child) => (
              <View
                class={`flex-row items-center justify-between gap-2 rounded-(--radius) border px-2.5 py-1.5 ${statusPillClass(child().status)}`}
              >
                <View class="flex-col flex-1">
                  <Text class="text-xs font-semibold text-foreground line-clamp-1">
                    {child().title}
                  </Text>
                  <Text class="text-xs text-muted-foreground line-clamp-1">
                    {child().summary}
                  </Text>
                </View>
                <StatusBadge status={child().status} label={child().badge} />
              </View>
            )}
          </Each>
        </View>
      </If>
    </View>
  );
}

export function TaskViewByLevel(props: { task: TaskItem; level: ViewLevel }) {
  return (
    <If when={props.level === "badge"}>
      <TaskBadgeCard task={props.task} />
    </If>
  );
}
