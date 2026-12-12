import { Clipboard, signal } from "nsh";
import { t } from "nsh/i18n";
import { distillTaskContext, handoffTask } from "../store/daemon";
import type { ContextCapsule, HandoffResult } from "../store/types";
import { Button, Menu, MenuItem, MenuSeparator, ToolIcon, pushToast, toolLabel, type ToolId } from "../ui";

export const handoffTargets: ToolId[] = ["codex", "claude-code", "opencode"];
const pending = signal<Record<string, boolean>>({});
export const isHandoffPending = (taskId: string) => Boolean(pending()[taskId]);
function finish(taskId: string) {
  pending.update((current) => { const next = { ...current }; delete next[taskId]; return next; });
}

/** Shared by the menu, artifact context menus, palette, and h shortcut. */
export async function runHandoff(taskId: string, targetAgent: string): Promise<HandoffResult | null> {
  if (isHandoffPending(taskId)) return null;
  pending.update((current) => ({ ...current, [taskId]: true }));
  try {
    const result = await handoffTask({ task_id: taskId, target_agent: targetAgent, launch: targetAgent !== "clipboard" });
    if (!result.ok) throw new Error(result.message);
    if (targetAgent === "clipboard") {
      const written = await Clipboard.writeText(result.markdown);
      if (written === "failed") throw new Error(t("handoff.copy_failed"));
      pushToast({ message: t(written === "requested" ? "handoff.copy_requested" : "handoff.copied"), description: result.capsule.id,
        kind: written === "requested" ? "info" : "success" });
    } else {
      const label = handoffTargets.includes(targetAgent as ToolId) ? toolLabel(targetAgent as ToolId) : targetAgent;
      pushToast({ message: t(result.launched ? "handoff.complete" : "handoff.prepared", { tool: label }),
        description: result.message, kind: "success" });
    }
    return result;
  } catch (error) {
    pushToast({ message: t("handoff.title"), description: String(error), kind: "error" });
    return null;
  } finally { finish(taskId); }
}

export async function runDistill(taskId: string, spaceId?: string): Promise<ContextCapsule | null> {
  if (isHandoffPending(taskId)) return null;
  pending.update((current) => ({ ...current, [taskId]: true }));
  try {
    const capsule = await distillTaskContext(taskId, spaceId);
    pushToast({ message: t("capsule.ready"), description: capsule.id, kind: "success" });
    return capsule;
  } catch (error) {
    pushToast({ message: t("capsule.distill_lcp"), description: String(error), kind: "error" });
    return null;
  } finally { finish(taskId); }
}

export interface HandoffMenuProps { taskId: string; spaceId?: string; compact?: boolean; }
export function HandoffMenu(props: HandoffMenuProps) {
  return <Menu placement="bottom" trigger={<Button label={t("handoff.trigger")} icon="share-2"
    size={props.compact ? "xs" : "sm"} variant="ghost" loading={isHandoffPending(props.taskId)} />}>
    <Each of={handoffTargets} key={(target) => target}>{(target) => <MenuItem
      accessibilityLabel={t("actions.hand_off_to_tool", { tool: toolLabel(target()) })}
      label={toolLabel(target())} leading={<ToolIcon toolId={target()} />}
      disabled={isHandoffPending(props.taskId)} onSelect={() => void runHandoff(props.taskId, target())} />}</Each>
    <MenuSeparator />
    <MenuItem label={t("handoff.copy_lcp")} icon="copy" disabled={isHandoffPending(props.taskId)}
      onSelect={() => void runHandoff(props.taskId, "clipboard")} />
    <MenuItem label={t("capsule.distill_lcp")} icon="layers" disabled={isHandoffPending(props.taskId)}
      onSelect={() => void runDistill(props.taskId, props.spaceId)} />
  </Menu>;
}
