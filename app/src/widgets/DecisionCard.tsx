import { signal, Text, View, type JSX } from "nsh";
import { t } from "nsh/i18n";
import {
  dismissTask,
  formatRelativeTime,
  invokeTaskAction,
  nowTick,
  resolveDecision,
  selectTask,
} from "../store/daemon";
import type { DecisionPrompt, TaskItem } from "../store/types";
import {
  Button,
  ContextMenu,
  EvidenceWell,
  Icon,
  IconButton,
  MenuItem,
  ProofCard,
  resolveToolId,
  Separator,
  ToolIcon,
} from "../ui";

export interface DecisionOptionsProps {
  decision?: DecisionPrompt | null;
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
  const options = () => props.limit === undefined ? props.decision?.options ?? [] : props.decision?.options.slice(0, props.limit) ?? [];
  const resolve = async (optionId: string) => {
    const prompt = props.decision;
    if (!prompt || resolving()) return;
    resolving.set({ decisionId: prompt.id, optionId });
    error.set(null);
    try {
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
        <Button label={option().label} size={props.size ?? "sm"}
          variant={option().danger ? "danger" : option().primary ? "primary" : "secondary"}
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
  const options = () => decision()?.options.slice(0, 3) ?? [];
  const evidence = () => decision()?.evidence.trim().split("\n").slice(0, 5).join("\n").slice(0, 700) ?? "";
  const focusTerminal = () => props.onFocusTerminal ? props.onFocusTerminal(props.task.id) : invokeTaskAction(props.task.id, "focus");
  const inspect = () => (props.onInspect ?? selectTask)(props.task.id);
  const mute = () => props.onMute ? props.onMute(props.task.id) : invokeTaskAction(props.task.id, "mute");
  const dismiss = () => (props.onDismiss ?? dismissTask)(props.task.id);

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
      <DecisionOptions decision={decision()} size={props.compact ? "xs" : "sm"} limit={3} onResolve={props.onResolve}>
        <If when={options().length === 0} else={
          <IconButton icon="terminal" size={props.compact ? "xs" : "sm"} accessibilityLabel={t("actions.jump_to_terminal")} shortcut="f" onPress={focusTerminal} />
        }>
          <Button label={t("actions.jump_to_terminal")} icon="terminal" size={props.compact ? "xs" : "sm"} variant="primary" onPress={focusTerminal} />
          <Button label={t("decision.mute")} icon="bell-off" size={props.compact ? "xs" : "sm"} variant="secondary" onPress={mute} />
          <Button label={t("common.dismiss")} icon="x" size={props.compact ? "xs" : "sm"} variant="ghost" onPress={dismiss} />
        </If>
        <IconButton icon="eye" size={props.compact ? "xs" : "sm"} accessibilityLabel={t("common.inspect")} onPress={inspect} />
      </DecisionOptions>
    </ProofCard>
  }>
    <MenuItem label={t("actions.jump_to_terminal")} icon="terminal" shortcut="f" onSelect={focusTerminal} />
    <MenuItem label={t("common.inspect")} icon="eye" onSelect={inspect} />
    <MenuItem label={t("decision.mute")} icon="bell-off" onSelect={mute} />
    <MenuItem label={t("common.dismiss")} icon="x" onSelect={dismiss} />
  </ContextMenu>;
}
