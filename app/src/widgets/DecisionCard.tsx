import { signal, Text, View, type JSX } from "nsh";
import { t } from "nsh/i18n";
import {
  dismissTask,
  getDaemonHost,
  getDaemonToken,
  getTaskSignal,
  formatRelativeTime,
  invokeTaskAction,
  nowTick,
  resolveDecision,
  selectTask,
} from "../store/daemon";
import type { DecisionPrompt, TaskItem } from "../store/types";
import {
  AlertDialog,
  Button,
  ContextMenu,
  EvidenceWell,
  Icon,
  IconButton,
  MenuItem,
  ProofCard,
  pushToast,
  resolveToolId,
  Separator,
  ToolIcon,
} from "../ui";

export const isDecisionNavigation = (id: string) => id === "focus" || id === "dismiss";
export const decisionOptionLabel = (id: string, label: string) => id === "focus" ? t("actions.jump_to_terminal")
  : id === "dismiss" ? t("decision.dismiss_alert") : label;
export function decisionWasFocused(task: TaskItem): boolean {
  const meta = task.payload?._meta;
  return !!task.decision && meta !== null && typeof meta === "object"
    && Boolean((meta as Record<string, unknown>).decision_focused_at);
}
export function DecisionFocusIndicator(props: { task: TaskItem }) {
  return <If when={decisionWasFocused(props.task)}><Text testID={`decision-focused-${props.task.id}`}
    accessibilityDescription={t("decision.focus_notice")} class="text-xs text-muted-foreground">{t("decision.focused")}</Text></If>;
}

/** Confirm the exact prompt/option, and discard consent if the prompt or daemon changes while the alert is open. */
export async function confirmDecisionOption(prompt: DecisionPrompt, optionId: string, task?: TaskItem): Promise<boolean> {
  const option = prompt.options.find((option) => option.id === optionId);
  if (!option) return isDecisionNavigation(optionId);
  if (!option.danger) return true;
  const host = getDaemonHost();
  const token = getDaemonToken();
  const identity = JSON.stringify(prompt);
  const confirmation = await AlertDialog.show({
    title: t("decision.confirm_danger_title"), description: t("decision.confirm_danger_body", { label: option.label }),
    actions: [{ id: "cancel", label: t("common.cancel"), role: "cancel" },
      { id: "confirm", label: option.label, role: "destructive" }],
  });
  return confirmation.action === "confirm" && host === getDaemonHost() && token === getDaemonToken()
    && (!task || JSON.stringify(getTaskSignal(task.id)?.().decision) === identity);
}

export function focusDecisionTask(taskId: string): void {
  const task = getTaskSignal(taskId)?.();
  if (task?.decision) void resolveDecision(task.decision.id, "focus").catch((cause) => pushToast({ message: String(cause), kind: "error" }));
  else invokeTaskAction(taskId, "focus");
}
export function dismissDecisionTask(taskId: string): void {
  const task = getTaskSignal(taskId)?.();
  if (task?.decision) void resolveDecision(task.decision.id, "dismiss").catch((cause) => pushToast({ message: String(cause), kind: "error" }));
  else dismissTask(taskId);
}

export interface DecisionOptionsProps {
  decision?: DecisionPrompt | null;
  task?: TaskItem;
  size?: "xs" | "sm";
  /** Cards bound their preview; the Inspector exposes every option. */
  limit?: number;
  onResolve?: (decisionId: string, optionId: string) => void | Promise<void>;
  children?: JSX.Element;
}

/** Shared commit strip with a request lock and feedback tied to the decision identity. */
export function DecisionOptions(props: DecisionOptionsProps) {
  const resolving = signal<{ decisionId: string; optionId: string } | null>(null);
  const error = signal<{ decisionId: string; message: string } | null>(null);
  const options = () => {
    const choices = props.decision?.options.filter((option) => !isDecisionNavigation(option.id)) ?? [];
    return props.limit === undefined ? choices : choices.slice(0, props.limit);
  };
  const resolve = async (optionId: string) => {
    const prompt = props.decision;
    if (!prompt || resolving()) return;
    resolving.set({ decisionId: prompt.id, optionId });
    error.set(null);
    try {
      const identity = JSON.stringify(prompt);
      if (!await confirmDecisionOption(prompt, optionId, props.task) || JSON.stringify(props.decision) !== identity) return;
      if (props.onResolve) await props.onResolve(prompt.id, optionId);
      else {
        const result = await resolveDecision(prompt.id, optionId);
        if (!result.ok) throw new Error(result.message);
      }
    } catch (cause) {
      error.set({ decisionId: prompt.id, message: t("decision.approve_failed", { cause: String(cause) }) });
    } finally { resolving.set(null); }
  };
  return <View class="gap-1.5 min-w-0">
    <View class="flex-row flex-wrap items-center gap-2">
      <Each of={options()} key={(option) => option.id}>{(option) =>
        <Button label={decisionOptionLabel(option().id, option().label)} size={props.size ?? "sm"}
          variant={option().danger ? "danger" : option().id === "dismiss" ? "ghost" : option().id === "focus" ? "outline" : option().primary ? "primary" : "secondary"}
          disabled={resolving() !== null}
          loading={resolving()?.decisionId === props.decision?.id && resolving()?.optionId === option().id}
          onPress={() => void resolve(option().id)} />
      }</Each>
      {props.children}
    </View>
    <If when={error()?.decisionId === props.decision?.id && error()?.message}>
      <Text role="alert" class="text-xs text-status-failed">{error()?.message}</Text>
    </If>
  </View>;
}

export interface DecisionCardProps {
  task: TaskItem;
  focused?: boolean;
  compact?: boolean;
  onResolve?: (decisionId: string, optionId: string) => void | Promise<void>;
  onFocusTerminal?: (taskId: string) => void;
  onInspect?: (taskId: string) => void;
  onMute?: (taskId: string) => void;
  onDismiss?: (taskId: string) => void;
}

/** A blocking request gets one Safelight frame, a concise proof and an explicit commit. */
export function DecisionCard(props: DecisionCardProps) {
  const decision = () => props.task.decision;
  const evidence = () => decision()?.evidence.trim().split("\n").slice(0, 5).join("\n").slice(0, 700) ?? "";
  const focusTerminal = () => (props.onFocusTerminal ?? focusDecisionTask)(props.task.id);
  const inspect = () => (props.onInspect ?? selectTask)(props.task.id);
  const mute = () => props.onMute ? props.onMute(props.task.id) : invokeTaskAction(props.task.id, "mute");
  const dismiss = () => (props.onDismiss ?? dismissDecisionTask)(props.task.id);

  return <ContextMenu trigger={
    <ProofCard selected={props.focused} compact={props.compact} testID={`decision-${props.task.id}`}
      accessibilityLabel={decision()?.question || props.task.summary || props.task.title}
      class="border-status-waiting bg-status-waiting-soft/40"
      frameBar={<>
        <Icon name="alert-triangle" size="sm" tone="status-waiting" />
        <ToolIcon toolId={resolveToolId(props.task.source_id, props.task.kind)} size="sm" />
        <Text class="flex-1 min-w-0 text-sm text-foreground line-clamp-1">{props.task.title}</Text>
        <If when={props.task.telemetry?.git_branch && props.task.telemetry.git_branch !== props.task.title}><Text class="max-w-40 font-mono text-xs text-muted-foreground line-clamp-1">{props.task.telemetry?.git_branch}</Text></If>
        <If when={(decision()?.blocking_count ?? 0) > 0}>
          <View accessibilityLabel={`${decision()?.blocking_count} ${t("decision.title")}`} class="rounded-full bg-status-waiting-soft px-2 py-0.5">
            <Text class="font-mono tabular-nums text-xs text-status-waiting">{decision()?.blocking_count}</Text>
          </View>
        </If>
        <Text class="shrink-0 font-mono tabular-nums text-xs text-muted-foreground">{formatRelativeTime(decision()?.created_at ?? props.task.updated_at, nowTick())}</Text>
      </>}>
      <Text role="header" class={`${props.compact ? "text-sm line-clamp-1" : "text-base line-clamp-2"} font-semibold text-foreground`}>{decision()?.question || props.task.summary || props.task.title}</Text>
      <If when={evidence()}><EvidenceWell class={props.compact ? "py-1 px-2" : undefined}>
        <Text class={`select-text font-mono text-xs text-foreground-secondary ${props.compact ? "line-clamp-2" : "line-clamp-5"}`}>{evidence()}</Text>
      </EvidenceWell></If>
      <If when={!props.compact}><Separator /></If>
      <DecisionFocusIndicator task={props.task} />
      <DecisionOptions task={props.task} decision={decision()} size={props.compact ? "xs" : "sm"} limit={3} onResolve={props.onResolve} />
      <View class="flex-row flex-wrap items-center gap-2">
        <Button label={t("actions.jump_to_terminal")} icon="terminal" size={props.compact ? "xs" : "sm"} variant="outline" onPress={focusTerminal} />
        <Button label={t("decision.dismiss_alert")} icon="x" size={props.compact ? "xs" : "sm"} variant="ghost" onPress={dismiss} />
        <IconButton icon="eye" size={props.compact ? "xs" : "sm"} accessibilityLabel={t("common.inspect")} onPress={inspect} />
      </View>
    </ProofCard>
  }>
    <MenuItem label={t("actions.jump_to_terminal")} icon="terminal" shortcut="f" onSelect={focusTerminal} />
    <MenuItem label={t("common.inspect")} icon="eye" onSelect={inspect} />
    <MenuItem label={t("decision.mute")} icon="bell-off" onSelect={mute} />
    <MenuItem label={t("decision.dismiss_alert")} icon="x" onSelect={dismiss} />
  </ContextMenu>;
}
