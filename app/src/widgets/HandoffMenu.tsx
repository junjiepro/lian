import { Clipboard, keymap, Scroll, signal, Text, View, type ViewRef } from "nsh";
import { t } from "nsh/i18n";
import { createReceipt, distillTaskContext, handoffTask } from "../store/daemon";
import type { ContextCapsule, HandoffResult } from "../store/types";
import { Button, Dialog, Menu, MenuItem, MenuSeparator, ToolIcon, pushToast, toolLabel, type ToolId } from "../ui";

export const handoffFailed = (result: HandoffResult) => !result.ok || (result.exit_code != null && result.exit_code !== 0);
export const handoffStatus = (result: HandoffResult) => t(handoffFailed(result) ? "handoff.launch_failed" : result.launched ? "handoff.launched" : "handoff.not_launched");
/** Preserve the daemon's exact command (or exact argv), including structured launch failures. */
export function handoffDetails(result: HandoffResult): string {
  return [
    `${t("handoff.packet_path")}: ${result.markdown_path || result.handoff_file || t("handoff.not_provided")}`,
    `${t("handoff.exact_command")}: ${result.command_display || (typeof result.command === "string" ? result.command : JSON.stringify(result.command)) || t("handoff.not_provided")}`,
    ...(result.command_display && Array.isArray(result.command) ? [`${t("handoff.argv")}: ${JSON.stringify(result.command)}`] : []),
    `${t("handoff.launch_state")}: ${handoffStatus(result)} (${t("handoff.launched_field")}: ${String(result.launched)})`,
    ...(result.exit_code != null ? [`${t("handoff.exit_code")}: ${result.exit_code}`] : []),
    ...(result.output_excerpt ? [`${t("handoff.output")}:\n${result.output_excerpt}`] : []),
    result.message,
  ].join("\n");
}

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
    if (targetAgent === "clipboard" && !handoffFailed(result)) {
      if (!result.markdown) { pushToast({ message: t("handoff.copy_failed"), description: handoffDetails(result), kind: "error" }); return result; }
      const written = await Clipboard.writeText(result.markdown);
      if (written === "failed") throw new Error(t("handoff.copy_failed"));
      pushToast({ message: t(written === "requested" ? "handoff.copy_requested" : "handoff.copied"), description: handoffDetails(result),
        kind: written === "requested" ? "info" : "success" });
    } else {
      pushToast({ message: handoffStatus(result), description: handoffDetails(result), timeout: 8000,
        kind: handoffFailed(result) ? "error" : result.launched ? "success" : "info" });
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

export async function copyRedactedReceipt(taskId: string): Promise<void> {
  if (isHandoffPending(taskId)) return;
  pending.update((current) => ({ ...current, [taskId]: true }));
  try {
    const result = await createReceipt({ task_id: taskId, format: "pr", include_diff: true, anonymize_paths: true });
    if (!result.content) throw new Error(t("handoff.copy_failed"));
    const written = await Clipboard.writeText(result.content);
    if (written === "failed") throw new Error(t("handoff.copy_failed"));
    pushToast({ message: t(written === "requested" ? "handoff.receipt_copy_requested" : "handoff.receipt_copied",
      { count: result.redactions_applied ?? 0 }), kind: written === "requested" ? "info" : "success" });
  } catch (error) {
    pushToast({ message: t("handoff.copy_receipt"), description: String(error), kind: "error" });
  } finally { finish(taskId); }
}

function HandoffResultDialog(props: { result: HandoffResult; onClose: () => void }) {
  // The mounted result owns Escape before Dashboard's panel fallback.
  keymap.bind("escape", props.onClose, { when: "always" });
  return <Dialog open title={t("handoff.title")} description={handoffStatus(props.result)}
    testID="handoff-result" class="w-[600px] max-h-full" onClose={props.onClose}
    onOpenChange={({ open }) => { if (!open) props.onClose(); }}
    footer={<Button label={t("common.close")} variant="secondary" size="sm" onPress={props.onClose} />}>
    <Scroll class="min-h-0 max-h-80" contentClass="gap-2"><View>
      <Text class="font-mono text-sm text-popover-foreground select-text">{handoffDetails(props.result)}</Text>
    </View></Scroll>
  </Dialog>;
}

export interface HandoffMenuProps { taskId: string; spaceId?: string; compact?: boolean; }
export function HandoffMenu(props: HandoffMenuProps) {
  const result = signal<HandoffResult | null>(null);
  let trigger: ViewRef | undefined;
  const closeResult = () => {
    // Return to the surviving trigger, outside the dismissed menu.
    if (!result()) return;
    result.set(null);
    trigger?.focus();
  };
  const handoff = async (target: string) => { const response = await runHandoff(props.taskId, target); if (response) result.set(response); };
  return <><Menu placement="bottom" trigger={<Button label={t("handoff.trigger")} icon="share-2" ref={(node) => { trigger = node; }}
    size={props.compact ? "xs" : "sm"} variant="ghost" loading={isHandoffPending(props.taskId)} />}>
    <Each of={handoffTargets} key={(target) => target}>{(target) => <MenuItem
      accessibilityLabel={t("actions.hand_off_to_tool", { tool: toolLabel(target()) })}
      label={toolLabel(target())} leading={<ToolIcon toolId={target()} />}
      disabled={isHandoffPending(props.taskId)} onSelect={() => void handoff(target())} />}</Each>
    <MenuSeparator />
    <MenuItem label={t("handoff.copy_lcp")} icon="copy" disabled={isHandoffPending(props.taskId)}
      onSelect={() => void handoff("clipboard")} />
    <MenuItem label={t("handoff.copy_receipt")} icon="shield" disabled={isHandoffPending(props.taskId)}
      onSelect={() => void copyRedactedReceipt(props.taskId)} />
    <MenuItem label={t("capsule.distill_lcp")} icon="layers" disabled={isHandoffPending(props.taskId)}
      onSelect={() => void runDistill(props.taskId, props.spaceId)} />
  </Menu>
    <If when={result()}>{(response) => <HandoffResultDialog result={response()} onClose={closeResult} />}</If>
  </>;
}
