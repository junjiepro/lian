import { signal, Text, View } from "nsh";
import { t } from "nsh/i18n";
import {
  dismissTask,
  formatRelativeTime,
  invokeTaskAction,
  nowTick,
  resolveDecision,
  selectTask,
} from "../store/daemon";
import type { TaskItem } from "../store/types";
import {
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

export interface DecisionCardProps {
  task: TaskItem;
  focused?: boolean;
  compact?: boolean;
  onResolve?: (decisionId: string, optionId: string) => void;
  onFocusTerminal?: (taskId: string) => void;
  onInspect?: (taskId: string) => void;
  onMute?: (taskId: string) => void;
  onDismiss?: (taskId: string) => void;
}

/** A blocking request gets one Safelight frame, a concise proof and an explicit commit. */
export function DecisionCard(props: DecisionCardProps) {
  const resolving = signal<string | null>(null);
  const decision = () => props.task.decision;
  const options = () => decision()?.options.slice(0, 3) ?? [];
  const evidence = () => decision()?.evidence.trim().split("\n").slice(0, 5).join("\n").slice(0, 700) ?? "";
  const focusTerminal = () => props.onFocusTerminal ? props.onFocusTerminal(props.task.id) : invokeTaskAction(props.task.id, "focus");
  const inspect = () => (props.onInspect ?? selectTask)(props.task.id);
  const mute = () => props.onMute ? props.onMute(props.task.id) : invokeTaskAction(props.task.id, "mute");
  const dismiss = () => (props.onDismiss ?? dismissTask)(props.task.id);
  const resolve = async (optionId: string) => {
    const prompt = decision();
    if (!prompt || resolving()) return;
    if (props.onResolve) { props.onResolve(prompt.id, optionId); return; }
    resolving.set(optionId);
    try {
      const result = await resolveDecision(prompt.id, optionId);
      if (!result.ok) throw new Error(result.message);
    } catch (error) {
      pushToast({ message: t("decision.approve_failed", { cause: String(error) }), kind: "error" });
    } finally { resolving.set(null); }
  };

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
      <View class="flex-row flex-wrap items-center gap-2">
        <Each of={options()} key={(option) => option.id}>
          {(option) => <Button label={option().label} size={props.compact ? "xs" : "sm"}
            variant={option().danger ? "danger" : option().primary ? "primary" : "secondary"}
            disabled={resolving() !== null} loading={resolving() === option().id}
            onPress={() => void resolve(option().id)} />}
        </Each>
        <If when={options().length === 0} else={
          <IconButton icon="terminal" size={props.compact ? "xs" : "sm"} accessibilityLabel={t("actions.jump_to_terminal")} shortcut="f" onPress={focusTerminal} />
        }>
          <Button label={t("actions.jump_to_terminal")} icon="terminal" size={props.compact ? "xs" : "sm"} variant="primary" onPress={focusTerminal} />
          <Button label={t("decision.mute")} icon="bell-off" size={props.compact ? "xs" : "sm"} variant="secondary" onPress={mute} />
          <Button label={t("common.dismiss")} icon="x" size={props.compact ? "xs" : "sm"} variant="ghost" onPress={dismiss} />
        </If>
        <IconButton icon="eye" size={props.compact ? "xs" : "sm"} accessibilityLabel={t("common.inspect")} onPress={inspect} />
      </View>
    </ProofCard>
  }>
    <MenuItem label={t("actions.jump_to_terminal")} icon="terminal" shortcut="f" onSelect={focusTerminal} />
    <MenuItem label={t("common.inspect")} icon="eye" onSelect={inspect} />
    <MenuItem label={t("decision.mute")} icon="bell-off" onSelect={mute} />
    <MenuItem label={t("common.dismiss")} icon="x" onSelect={dismiss} />
  </ContextMenu>;
}
