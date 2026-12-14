import { batch, cleanup, computed, effect, keymap, List, signal, Text, untracked, View, windowSize, type InputRef, type ListRef, type ViewRef } from "nsh";
import { Application } from "nsh/desktop";
import { t } from "nsh/i18n";
import {
  activePanel, activeSpace, activeSpaceId, allBoards, allSpaces, clearPickedArtifacts, closePanel,
  deliveredArtifacts, distillTaskContext, fetchSpaces, getActionFeedback, getActiveBoardId, getDaemonHost, getDaemonToken,
  getLastError, getSelectedArtifactId, getSelectedTaskId, getTaskSignal, handoffTask, invokeTaskAction, isConnected, nowTick, pickedArtifactIds, refreshAllSources,
  resolveDecision, runningCount, selectBoard, selectedTaskId, selectSpace, selectorMatches, spaceMatchesTask, taskOrder, togglePickArtifact,
} from "../store/daemon";
import type { ArtifactItem, HandoffResult, TaskItem } from "../store/types";
import { decisionWasFocused, isDecisionNavigation } from "../widgets/DecisionCard";
import { handoffDetails, handoffStatus } from "../widgets/HandoffMenu";
import { CellButton, CellToast, Dialog, TextField, terminalCell } from "../ui";
import { CommandPalette } from "./CommandPalette";

interface TerminalEntry { id: string; taskId: string; artifactId?: string; }
interface TerminalTab { id: string; title: string; kind: "space" | "board"; }
interface DetailLine { index: number; text: string; heading: boolean; muted: boolean; }
interface PendingDangerOption { taskId: string; decisionId: string; optionId: string; label: string; }
export const terminalDetailVisible = signal(false);

// Titles are data, not terminal control sequences. Keep a complete code point at cell cuts.
function cellWidth(value: string): number {
  let width = 0;
  for (const char of value) {
    if (/\p{Mark}/u.test(char)) continue;
    const cp = char.codePointAt(0)!;
    width += cp >= 0x2e80 && cp !== 0x303f ? 2 : 1;
  }
  return width;
}
function fitCells(value: string, limit: number): string {
  const text = value.replace(/[\u0000-\u001f\u007f-\u009f]/g, " ");
  if (cellWidth(text) <= limit) return text;
  let result = "";
  for (const char of text) {
    if (cellWidth(result + char) > Math.max(0, limit - 1)) break;
    result += char;
  }
  return limit > 0 ? `${result}…` : "";
}
/** Wrap evidence without dropping characters or allowing data to emit terminal controls. */
function wrapCells(value: string, limit: number): string[] {
  const lines: string[] = [];
  for (const paragraph of value.replace(/\r\n?/g, "\n").replace(/\t/g, "    ").replace(/[\u0000-\u0009\u000b-\u001f\u007f-\u009f]/g, " ").split("\n")) {
    let line = "";
    let width = 0;
    for (const char of paragraph) {
      const size = cellWidth(char);
      if (width + size > limit && width > 0) { lines.push(line); line = ""; width = 0; }
      line += char;
      width += size;
    }
    lines.push(line);
  }
  return lines;
}
function padCells(value: string, limit: number): string {
  const text = fitCells(value, limit);
  return text + " ".repeat(Math.max(0, limit - cellWidth(text)));
}
function contextPercent(task?: TaskItem | null): string {
  const telemetry = task?.telemetry;
  return telemetry?.context_max_tokens && telemetry.context_used_tokens != null
    ? `${Math.round(telemetry.context_used_tokens / telemetry.context_max_tokens * 100)}%` : "—";
}
function artifactEvidence(artifact: ArtifactItem): string {
  return Object.entries(artifact.preview ?? {}).filter(([, value]) => value != null)
    .map(([key, value]) => `${key}: ${typeof value === "string" ? value : JSON.stringify(value)}`).join("\n");
}
function age(task: TaskItem): string {
  const seconds = Math.max(0, Math.floor((nowTick() - task.updated_at) / 1000));
  return seconds < 60 ? `${seconds}s` : seconds < 3600 ? `${Math.floor(seconds / 60)}m`
    : seconds < 86400 ? `${Math.floor(seconds / 3600)}h` : `${Math.floor(seconds / 86400)}d`;
}

/** Outcome-first terminal workspace. Header, rows and keybar each occupy whole cells. */
export function TerminalDashboard() {
  const view = signal<"inbox" | "delivered" | "space" | "board">("inbox");
  const measuredWidth = signal(0);
  const columns = computed(() => Math.floor((measuredWidth() || windowSize().width) / terminalCell.width));
  const dualPane = computed(() => columns() >= 90);
  const tableColumns = computed(() => (dualPane() ? Math.floor(columns() * 0.6) : columns()) - 2);
  const focusedId = signal<string | null>(null);
  const detailOpen = signal(false);
  const focusedPane = signal<"list" | "detail">("list");
  const detailScroll = signal(0);
  const detailWidth = signal(0);
  const detailHeight = signal(0);
  const pendingDangerOption = signal<PendingDangerOption | null>(null);
  const filterOpen = signal(false);
  const filterEditing = signal(false);
  const query = signal("");
  const helpOpen = signal(false);
  const paletteOpen = signal(false);
  const pickedTasks = signal<string[]>([]);
  const notice = signal<string | null>(null);
  const pending = signal(false);
  const handoffResult = signal<{ taskId: string; result: HandoffResult } | null>(null);
  let noticeTimer: ReturnType<typeof setTimeout> | undefined;
  let filter: InputRef | undefined;
  let list: ListRef | undefined;
  let terminal: ViewRef | undefined;
  let alive = true;
  cleanup(() => { alive = false; if (noticeTimer !== undefined) clearTimeout(noticeTimer); terminalDetailVisible.set(false); });
  const toast = (message: string) => {
    if (!alive) return;
    notice.set(message);
    if (noticeTimer !== undefined) clearTimeout(noticeTimer);
    noticeTimer = setTimeout(() => notice.set(null), 5000);
  };
  effect(() => {
    getDaemonHost(); getDaemonToken();
    untracked(() => { void fetchSpaces().catch(() => { /* The task table remains usable offline. */ }); });
  });
  const tabs = computed<TerminalTab[]>(() => {
    const candidates: TerminalTab[] = [
      ...allSpaces().map((space) => ({ id: space.manifest.id, title: space.manifest.name, kind: "space" as const })),
      ...allBoards().map((board) => ({ id: board.id, title: board.name, kind: "board" as const })),
    ];
    const visible = candidates.slice(0, 7);
    const current = candidates.find((tab) => view() === tab.kind && tab.id === (tab.kind === "space" ? activeSpaceId() : getActiveBoardId()));
    if (current && !visible.includes(current)) visible.splice(6, 1, current);
    return visible;
  });
  const scopeMatches = (task: TaskItem): boolean => {
    if (view() === "space") return Boolean(activeSpace() && spaceMatchesTask(activeSpace()!, task));
    if (view() !== "board") return true;
    const widgets = allBoards().find((board) => board.id === getActiveBoardId())?.widgets ?? [];
    return widgets.length === 0 || widgets.some((widget) => widget.view_level !== "hidden" && selectorMatches(widget.selector, task));
  };
  const baseEntries = computed<TerminalEntry[]>(() => {
    const entries: TerminalEntry[] = [];
    for (const id of taskOrder()) {
      const task = getTaskSignal(id)?.();
      if (!task || !scopeMatches(task)) continue;
      if (task.parent_id) {
        const parent = getTaskSignal(task.parent_id)?.();
        if (parent && scopeMatches(parent)) continue;
      }
      const artifacts = task.artifacts?.filter((artifact) => !artifact.archived) ?? [];
      if (view() === "delivered") {
        for (const artifact of artifacts) entries.push({ id: `artifact:${artifact.id}`, taskId: id, artifactId: artifact.id });
        if (!artifacts.length && task.status === "succeeded") entries.push({ id: `task:${id}`, taskId: id });
      } else {
        if (view() === "inbox" && task.status === "succeeded" && !task.decision) continue;
        if (task.decision || !artifacts.length) entries.push({ id: `task:${id}`, taskId: id });
        for (const artifact of artifacts) entries.push({ id: `artifact:${artifact.id}`, taskId: id, artifactId: artifact.id });
      }
    }
    return entries;
  });
  const artifactOf = (entry: TerminalEntry): ArtifactItem | undefined => getTaskSignal(entry.taskId)?.()?.artifacts?.find((artifact) => artifact.id === entry.artifactId);
  const entryTitle = (entry: TerminalEntry): string => artifactOf(entry)?.title || getTaskSignal(entry.taskId)?.()?.title || entry.taskId;
  const rows = computed(() => {
    const terms = query().trim().toLowerCase().split(/\s+/).filter(Boolean);
    return baseEntries().filter((entry) => {
      if (!terms.length) return true;
      const task = getTaskSignal(entry.taskId)?.();
      const artifact = artifactOf(entry);
      const text = `${entryTitle(entry)} ${task?.source_id} ${task?.summary} ${task?.decision?.question ?? ""} ${artifact?.summary ?? ""} ${task?.telemetry?.git_branch ?? ""}`.toLowerCase();
      return terms.every((term) => text.includes(term));
    });
  });
  // Selection and detail scrolling never rescan the task collection on a keystroke.
  const rowIndexes = computed(() => new Map(rows().map((entry, index) => [entry.id, index])));
  const selected = computed(() => rows()[rowIndexes().get(focusedId() ?? "") ?? 0] ?? null);
  const task = () => selected() ? getTaskSignal(selected()!.taskId)?.() ?? null : null;
  // Palette results share selectedTaskId/openInspector with the terminal detail surface.
  const previewTask = () => activePanel() === "inspector" && getSelectedTaskId() ? getTaskSignal(getSelectedTaskId()!)?.() ?? task() : task();
  const previewArtifact = () => {
    const entry = selected();
    const current = previewTask();
    const artifactId = activePanel() === "inspector" ? getSelectedArtifactId() : undefined;
    if (artifactId) return current?.artifacts?.find((artifact) => artifact.id === artifactId && !artifact.archived);
    return entry && entry.taskId === current?.id ? artifactOf(entry) : current?.artifacts?.find((artifact) => !artifact.archived);
  };
  const resolveOptions = () => previewTask()?.decision?.options.filter((option) => !isDecisionNavigation(option.id)) ?? [];
  const detailVisible = computed(() => Boolean(previewTask()) && (dualPane() || detailOpen() || activePanel() === "inspector"));
  const connectionTag = () => `[${t(isConnected() ? "tui.live_tag" : "tui.stale_tag")}]`;
  const connectionBanner = () => t(taskOrder().length ? "tui.reconnecting_banner" : "tui.offline_banner", { host: getDaemonHost() });
  const requireOnline = () => {
    if (isConnected()) return true;
    toast(t("tui.offline_banner", { host: getDaemonHost() }));
    return false;
  };
  const pickCount = () => pickedArtifactIds().length + pickedTasks().length;
  const isPicked = (entry: TerminalEntry) => entry.artifactId ? pickedArtifactIds().includes(entry.artifactId) : pickedTasks().includes(entry.taskId);
  const inboxCount = computed(() => taskOrder().filter((id) => { const item = getTaskSignal(id)?.(); return item && !item.parent_id && (item.status !== "succeeded" || item.decision); }).length);
  const deliveredCount = computed(() => taskOrder().reduce((count, id) => {
    const item = getTaskSignal(id)?.();
    if (!item || item.parent_id) return count;
    const artifacts = item.artifacts?.filter((artifact) => !artifact.archived).length ?? 0;
    return count + (artifacts || (item.status === "succeeded" ? 1 : 0));
  }, 0));
  const activeTab = () => view() === "space" ? `space:${activeSpaceId()}` : view() === "board" ? `board:${getActiveBoardId()}` : view();
  const headerTabs = computed(() => {
    const fixed = `[1] ${t("nav.inbox")} (${inboxCount()}) [2] ${t("nav.delivered")} (${deliveredCount()})`;
    const end = `${runningCount()} ${t("tui.developing")}${pickCount() ? ` · ${t("tui.compare_count", { count: pickCount() })}` : ""}`;
    let budget = Math.max(0, columns() - cellWidth(`${t("app.name")} ${connectionTag()} │ ${fixed} │ ${end}`) - 2);
    const all = tabs();
    const current = all.findIndex((tab) => `${tab.kind}:${tab.id}` === activeTab());
    const shown: { key: string; text: string }[] = [];
    // Show the active Space even if its original slot is beyond the narrow header's budget.
    const order = current >= 0 ? [current, ...all.map((_, index) => index).filter((index) => index !== current)] : all.map((_, index) => index);
    for (const index of order) {
      if (budget < 7) break;
      const tab = all[index];
      const text = ` [${index + 3}] ${fitCells(tab.title, Math.min(18, budget - 5))}`;
      shown.push({ key: `${tab.kind}:${tab.id}`, text });
      budget -= cellWidth(text);
    }
    return { fixed, end, shown };
  });
  const evidenceColumns = computed(() => Math.max(2, Math.floor((detailWidth() || (dualPane() ? columns() * 0.4 : columns()) * terminalCell.width) / terminalCell.width) - 2));
  const evidenceRows = computed(() => Math.max(1, Math.floor((detailHeight() || windowSize().height - terminalCell.height * 10) / terminalCell.height)));
  const detailContent = computed(() => {
    const lines: DetailLine[] = [];
    const add = (value: string, heading = false, muted = false) => {
      for (const text of wrapCells(value, evidenceColumns())) lines.push({ index: lines.length, text, heading, muted });
    };
    const current = previewTask();
    let questionStart = -1;
    let questionEnd = -1;
    if (current) {
      add(current.title, true);
      const packet = handoffResult();
      if (packet?.taskId === current.id) { add(t("handoff.title"), true); add(handoffDetails(packet.result)); }
      if (current.decision) {
        if (decisionWasFocused(current)) add(`${t("decision.focused")} · ${t("decision.focus_notice")}`, false, true);
        add(t("decision.question"), true);
        questionStart = lines.length;
        add(current.decision.question);
        questionEnd = lines.length;
        if (current.decision.evidence) add(current.decision.evidence, false, true);
      }
      add(t("artifact.verdict"), true);
      add(previewArtifact()?.summary || current.summary || t("tui.no_verdict"));
      const inspected = previewArtifact();
      const artifacts = inspected ? [inspected] : current.artifacts?.filter((artifact) => !artifact.archived) ?? [];
      if (artifacts.length) add(t("artifact.title"), true);
      for (const artifact of artifacts) {
        add(artifact.title);
        if (artifact.summary) add(artifact.summary, false, true);
        const evidence = artifactEvidence(artifact);
        if (evidence) add(evidence, false, true);
        if (artifact.uri) add(artifact.uri, false, true);
      }
      add(t("tui.telemetry"), true);
      add(`Model: ${current.telemetry?.model ?? "—"}`, false, true);
      add(`Ctx%: ${contextPercent(current)} · ${t("tui.cost")}: ${current.telemetry?.cost_usd != null ? `$${current.telemetry.cost_usd.toFixed(4)}` : "—"}`, false, true);
      add(`${t("artifact.branch")}: ${current.telemetry?.git_branch ?? "—"}`, false, true);
      if (pickCount() > 0) {
        add(t("tui.compare_count", { count: pickCount() }), true);
        for (const id of pickedArtifactIds()) add(`✓ ${deliveredArtifacts().find((artifact) => artifact.id === id)?.title ?? id}`, false, true);
        for (const id of pickedTasks()) add(`✓ ${getTaskSignal(id)?.()?.title ?? id}`, false, true);
      }
    }
    return { lines, questionStart, questionEnd };
  });
  const scrollOffset = computed(() => Math.min(detailScroll(), Math.max(0, detailContent().lines.length - evidenceRows())));
  const visibleDetailLines = computed(() => detailContent().lines.slice(scrollOffset(), scrollOffset() + evidenceRows()));
  const questionVisible = () => detailVisible() && detailContent().questionStart >= scrollOffset()
    && detailContent().questionEnd <= scrollOffset() + evidenceRows() && detailContent().questionStart >= 0;
  const reset = () => {
    focusedId.set(null); detailOpen.set(false); focusedPane.set("list"); detailScroll.set(0); pendingDangerOption.set(null); closePanel();
  };
  const switchBoard = (id: string) => { batch(() => { selectSpace(null); selectBoard(id); view.set("board"); reset(); }); };
  const switchSpace = (id: string) => { batch(() => { selectSpace(id); view.set("space"); reset(); }); };
  const switchNumber = (number: number) => {
    if (blocked()) return;
    if (focusedPane() === "detail" && detailVisible() && number <= 3) {
      const option = resolveOptions()[number - 1];
      if (option) approve(option.id);
      return;
    }
    if (number <= 2) batch(() => { selectSpace(null); view.set(number === 1 ? "inbox" : "delivered"); reset(); });
    else { const tab = tabs()[number - 3]; if (tab) (tab.kind === "space" ? switchSpace : switchBoard)(tab.id); }
  };
  const blocked = () => helpOpen() || paletteOpen() || filterEditing();
  const move = (delta: number) => {
    if (blocked()) return;
    if (focusedPane() === "detail" && detailVisible()) {
      detailScroll.set(Math.max(0, Math.min(scrollOffset() + delta, detailContent().lines.length - evidenceRows())));
      return;
    }
    const entries = rows();
    if (!entries.length) return;
    const at = rowIndexes().get(selected()?.id ?? "") ?? 0;
    const index = ((at + delta) % entries.length + entries.length) % entries.length;
    if (activePanel() === "inspector") closePanel();
    focusedId.set(entries[index].id);
    selectedTaskId.set(entries[index].taskId);
    list?.scrollToIndex({ index, animated: false, viewPosition: 0.5 });
  };
  const run = async (action: () => Promise<string>) => {
    if (pending()) return;
    pending.set(true);
    try { toast(await action()); } catch (error) { toast(String(error)); }
    finally { if (alive) pending.set(false); }
  };
  const executeDecision = (decisionId: string, optionId: string) => {
    if (!requireOnline()) return;
    void run(async () => {
      const result = await resolveDecision(decisionId, optionId);
      if (!result.ok) throw new Error(result.message);
      return result.message || t("decision.resolved");
    });
  };
  const approve = (optionId: string) => {
    if (blocked() || !detailVisible() || pending()) return;
    if (pendingDangerOption()) { pendingDangerOption.set(null); return; }
    if (!requireOnline()) return;
    const current = previewTask();
    const decision = current?.decision;
    const option = decision?.options.find((option) => option.id === optionId);
    if (!current || !decision || !option) return;
    focusedPane.set("detail");
    if (option.danger === true) {
      pendingDangerOption.set({ taskId: current.id, decisionId: decision.id, optionId: option.id, label: option.label });
      terminal?.focus(); // Unbound keys must reach the confirmation's cancellation handler too.
    } else executeDecision(decision.id, option.id);
  };
  const approvePrimary = () => {
    if (blocked() || !detailVisible()) return;
    if (!requireOnline()) return;
    if (!questionVisible()) return;
    const primary = resolveOptions().find((option) => option.primary && !option.danger);
    if (primary) approve(primary.id);
  };
  const confirmDanger = () => {
    const confirmation = pendingDangerOption();
    if (!confirmation) return;
    pendingDangerOption.set(null);
    const current = previewTask();
    if (!blocked() && detailVisible() && current?.id === confirmation.taskId && current.decision?.id === confirmation.decisionId
      && current.decision.options.some((option) => option.id === confirmation.optionId && option.danger === true)) {
      executeDecision(confirmation.decisionId, confirmation.optionId);
    }
  };
  const open = () => {
    if (blocked() || !selected()) return;
    batch(() => {
      selectedTaskId.set(selected()!.taskId);
      detailOpen.set(true);
      focusedPane.set("detail");
    });
    terminal?.focus();
  };
  const togglePane = () => {
    if (blocked() || !detailVisible()) return;
    batch(() => {
      const next = focusedPane() === "list" ? "detail" : "list";
      focusedPane.set(next);
      if (next === "list" && !dualPane()) { detailOpen.set(false); closePanel(); }
    });
    terminal?.focus();
  };
  const pick = () => {
    if (blocked() || !selected()) return;
    const entry = selected()!;
    if (!isPicked(entry) && pickCount() >= 3) { toast(t("compare.limit")); return; }
    if (entry.artifactId) togglePickArtifact(entry.artifactId);
    else pickedTasks.update((ids) => ids.includes(entry.taskId) ? ids.filter((id) => id !== entry.taskId) : [...ids, entry.taskId]);
  };
  const invoke = (actionId: string) => {
    if (blocked() || pending() || !requireOnline()) return;
    const current = previewTask();
    if (current) invokeTaskAction(current.id, actionId);
  };
  const focus = () => {
    if (blocked() || pending() || !requireOnline()) return;
    const current = previewTask();
    if (current?.decision) executeDecision(current.decision.id, "focus");
    else if (current) invokeTaskAction(current.id, "focus");
  };
  const dismissAlert = () => {
    if (blocked() || !detailVisible() || pending() || !requireOnline()) return;
    const decision = previewTask()?.decision;
    if (decision) executeDecision(decision.id, "dismiss");
  };
  const handoff = () => {
    if (blocked() || !requireOnline()) return;
    const current = previewTask();
    if (!current) return;
    void run(async () => {
      const capsule = await distillTaskContext(current.id, current.space_id ?? activeSpaceId() ?? undefined);
      if (!requireOnline()) return t("tui.offline_banner", { host: getDaemonHost() });
      const result = await handoffTask({ capsule_id: capsule.id, target_agent: "codex", launch: false });
      if (alive) batch(() => { handoffResult.set({ taskId: current.id, result }); detailOpen.set(true); focusedPane.set("detail"); detailScroll.set(0); });
      return handoffStatus(result);
    });
  };
  const escape = () => {
    if (helpOpen()) helpOpen.set(false);
    else if (paletteOpen()) paletteOpen.set(false);
    else if (filterOpen()) { filter?.blur(); batch(() => { query.set(""); filterOpen.set(false); }); }
    else if (focusedPane() === "detail" || detailOpen() || activePanel() !== "none") {
      batch(() => { focusedPane.set("list"); detailOpen.set(false); closePanel(); });
      terminal?.focus();
    }
    else { pickedTasks.set([]); clearPickedArtifacts(); }
  };
  const toggleHelp = () => { if (!paletteOpen() && !filterOpen()) helpOpen.update((value) => !value); };
  // A confirmation consumes its next key: only y commits; every other key cancels without acting.
  const command = (action: () => void) => () => {
    if (pendingDangerOption()) { pendingDangerOption.set(null); return; }
    action();
  };
  keymap.bind("j", command(() => move(1)), { when: "notEditing", repeat: true });
  keymap.bind("k", command(() => move(-1)), { when: "notEditing", repeat: true });
  keymap.bind("down", command(() => move(1)), { when: "notEditing", overFocused: true, repeat: true });
  keymap.bind("up", command(() => move(-1)), { when: "notEditing", overFocused: true, repeat: true });
  keymap.bind("pagedown", command(() => move(Math.max(1, evidenceRows() - 1))), { when: "notEditing", overFocused: true, repeat: true });
  keymap.bind("pageup", command(() => move(-Math.max(1, evidenceRows() - 1))), { when: "notEditing", overFocused: true, repeat: true });
  effect(() => {
    if (blocked()) return; // Dialogs and the palette keep their own Enter/Tab/focus behavior.
    cleanup(keymap.bind("enter", command(open), { when: "notEditing", overFocused: true }));
    cleanup(keymap.bind("space", command(pick), { when: "notEditing", overFocused: true }));
    if (detailVisible()) {
      cleanup(keymap.bind("tab", command(togglePane), { when: "notEditing", overFocused: true }));
      cleanup(keymap.bind("shift+tab", command(togglePane), { when: "notEditing", overFocused: true }));
    }
  });
  keymap.bind("a", command(approvePrimary), { when: "notEditing" });
  keymap.bind("y", confirmDanger, { when: "notEditing", overFocused: true });
  keymap.bind("f", command(focus), { when: "notEditing" });
  keymap.bind("d", command(dismissAlert), { when: "notEditing" });
  keymap.bind("h", command(handoff), { when: "notEditing" });
  keymap.bind("/", command(() => { if (!helpOpen() && !paletteOpen()) { filterOpen.set(true); filter?.focus(); } }), { when: "notEditing" });
  keymap.bind("shift+/", command(toggleHelp), { when: "notEditing" });
  keymap.bind("mod+k", command(() => { helpOpen.set(false); filter?.blur(); paletteOpen.update((value) => !value); }), { when: "always" });
  keymap.bind("r", command(() => { if (!blocked() && requireOnline()) refreshAllSources(); }), { when: "notEditing" });
  keymap.bind("escape", command(escape), { when: "always", overFocused: true });
  keymap.bind("q", command(() => Application.quit()), { when: "notEditing" });
  for (let number = 1; number <= 9; number += 1) keymap.bind(String(number), command(() => switchNumber(number)), { when: "notEditing", overFocused: true });
  effect(() => { if (filterOpen() && !paletteOpen()) filter?.focus(); });
  effect(() => { terminalDetailVisible.set(detailVisible()); });
  const inspectionIdentity = computed(() => JSON.stringify([previewTask()?.id, previewArtifact()?.id]));
  effect(() => {
    inspectionIdentity();
    untracked(() => batch(() => { detailScroll.set(0); pendingDangerOption.set(null); }));
  });
  const decisionIdentity = computed(() => JSON.stringify(previewTask()?.decision ?? null));
  effect(() => {
    decisionIdentity(); isConnected(); getDaemonHost(); getDaemonToken(); detailVisible();
    untracked(() => pendingDangerOption.set(null));
  });
  effect(() => {
    if (!dualPane() && !detailOpen() && activePanel() !== "inspector") untracked(() => focusedPane.set("list"));
    if (activePanel() === "inspector") untracked(() => focusedPane.set("detail"));
  });
  effect(() => { untracked(() => terminal?.focus()); });
  effect(() => { const feedback = getActionFeedback(); if (feedback) untracked(() => toast(feedback.message)); });
  const formatRow = (entry?: TerminalEntry): string => {
    const width = Math.max(8, tableColumns() - 30);
    const item = entry ? getTaskSignal(entry.taskId)?.() : null;
    const mark = entry ? entry.artifactId || item?.status === "succeeded" ? "✓" : item?.decision || item?.status === "waiting_input" || item?.status === "failed" ? "!" : "●" : " ";
    return `${entry && entry.id === selected()?.id ? "▸" : " "} ${mark} ${entry && isPicked(entry) ? "✓" : " "} ${padCells(entry ? entryTitle(entry) : t("tui.title"), width)} ${padCells(item?.source_id ?? t("tui.source"), 11)} ${padCells(entry ? contextPercent(item) : "Ctx%", 4)} ${padCells(item ? age(item) : t("tui.age"), 5)}`;
  };
  const preview = () => <View class="flex-1 min-w-0 min-h-0" testID="terminal-detail">
    <Text class="h-[16px] shrink-0 line-clamp-1 font-mono font-semibold text-foreground bg-muted px-2" testID="terminal-pane-detail">
      {focusedPane() === "detail" ? "▸" : " "} [{t("tui.pane_detail")}]
    </Text>
    <If when={previewTask()} else={<Text class="text-muted-foreground px-2">{t("tui.select_instruction")}</Text>}>{(current) => <>
      <View class="flex-1 min-h-0 overflow-hidden px-2" testID="terminal-evidence"
        onLayout={({ bounds }) => batch(() => { detailWidth.set(bounds.size.width); detailHeight.set(bounds.size.height); })}>
        <Each of={visibleDetailLines()} key={(line) => line.index}>{(line) =>
          <Text class={`h-[16px] shrink-0 line-clamp-1 font-mono ${line().heading ? "font-semibold text-foreground" : line().muted ? "text-muted-foreground" : "text-foreground"}`}>{line().text || " "}</Text>
        }</Each>
      </View>
      <If when={detailContent().lines.length > evidenceRows()}>
        <Text class="h-[16px] shrink-0 line-clamp-1 font-mono text-muted-foreground px-2" testID="terminal-scroll-hint">
          {t("tui.scroll_hint", { start: scrollOffset() + 1, end: Math.min(detailContent().lines.length, scrollOffset() + evidenceRows()), total: detailContent().lines.length })}
        </Text>
      </If>
      <If when={current().decision}>{(decision) => <View class="shrink-0 px-2">
        <Each of={resolveOptions()} key={(option) => option.id}>{(option, index) => <CellButton
          accessibilityLabel={`[${index() + 1}] ${option().label}${option().danger ? " [!]" : ""}`} testID={`terminal-decision-${option().id}`}
          disabled={pending() || !isConnected()} onPress={() => approve(option().id)}>
          <Text class={`line-clamp-1 font-mono ${option().primary ? "font-semibold text-foreground" : "text-foreground"}`}>
            {fitCells(`[${index() + 1}]${option().danger ? " [!]" : ""}${option().primary ? " *" : ""} ${option().label}`, evidenceColumns())}
          </Text>
        </CellButton>}</Each>
        <If when={resolveOptions().length > 0}><Text class="h-[16px] shrink-0 line-clamp-1 font-mono text-muted-foreground" testID="terminal-decision-hint">
          {fitCells(t("tui.decision_hint", { count: Math.min(3, resolveOptions().length) }), evidenceColumns())}
        </Text></If>
      </View>}</If>
      <View class="shrink-0 px-2">
        <CellButton label={`f ${t("actions.jump_to_terminal")}`} disabled={pending() || !isConnected()} onPress={focus} />
        <If when={current().decision}><CellButton label={`d ${t("decision.dismiss_alert")}`} disabled={pending() || !isConnected()} onPress={dismissAlert} /></If>
        <CellButton label={`h ${t("tui.handoff")}`} disabled={pending() || !isConnected()} onPress={handoff} />
        <Each of={current().actions.filter((action) => !isDecisionNavigation(action.id))} key={(action) => action.id}>{(action) => <CellButton label={action().label} disabled={pending() || !isConnected()}
          onPress={() => invoke(action().id)} />}</Each>
      </View>
      <Text class="h-[16px] shrink-0 line-clamp-1 font-mono text-muted-foreground px-2">{t("tui.detail_back")}</Text>
    </>}</If>
  </View>;

  return <View class="flex-1 min-w-0 min-h-0 bg-background" testID="terminal-dashboard" ref={(value) => { terminal = value; }} focusable
    accessibilityLabel={`${t("app.name")} · ${t(focusedPane() === "list" ? "tui.pane_list" : "tui.pane_detail")}`}
    captureKeys={pendingDangerOption() ? "all" : "none"} onKeyDown={() => pendingDangerOption.set(null)}
    onLayout={({ bounds }) => measuredWidth.set(bounds.size.width)}>
    <View class="h-[16px] shrink-0 bg-muted" testID="terminal-topbar">
      <Text class="line-clamp-1 text-foreground">
        {t("app.name")} {connectionTag()} │ <Text testID="terminal-nav-inbox" class={view() === "inbox" ? "font-semibold bg-primary text-primary-foreground" : "text-foreground"}>[1] {t("nav.inbox")} ({inboxCount()})</Text>
        {" "}<Text testID="terminal-nav-delivered" class={view() === "delivered" ? "font-semibold bg-primary text-primary-foreground" : "text-foreground"}>[2] {t("nav.delivered")} ({deliveredCount()})</Text>
        <Each of={headerTabs().shown} key={(tab) => tab.key}>{(tab) => <Text class={tab().key === activeTab() ? "font-semibold bg-primary text-primary-foreground" : "text-foreground"}>{tab().text}</Text>}</Each>
        {" │ "}{headerTabs().end}
      </Text>
    </View>
    <If when={!isConnected()}><Text class="h-[16px] shrink-0 line-clamp-1 font-mono text-foreground bg-muted" testID="terminal-connection-banner"
      accessibilityLabel={`${connectionBanner()}${getLastError() ? ` · ${getLastError()}` : ""}`}>
      {fitCells(connectionBanner(), columns())}
    </Text></If>
    <If when={pendingDangerOption()}>{(option) => <Text class="shrink-0 line-clamp-2 font-mono font-semibold text-foreground bg-muted" testID="terminal-danger-confirm">
      [y / Esc] {t("tui.confirm_danger", { label: option().label })}
    </Text>}</If>
    <If when={filterOpen()}><View class="h-[16px] shrink-0 flex-row bg-muted px-2" testID="terminal-filter">
      <Text class="text-foreground">/ </Text><TextField density="cell" ref={(input) => { filter = input; input.focus(); }}
        value={query()} onChange={query.set} accessibilityLabel={t("tui.filter_label")} placeholder={t("tui.filter_placeholder")}
        onFocus={() => filterEditing.set(true)} onBlur={() => filterEditing.set(false)} onSubmit={() => filter?.blur()} />
      <Text class="text-muted-foreground"> Esc</Text>
    </View></If>
    <View class="flex-1 min-h-0 min-w-0 flex-row">
      <If when={!dualPane() && (detailOpen() || activePanel() === "inspector")} else={
        <View class="min-w-0 min-h-0" style={{ width: dualPane() ? `${60}%` : "100%" }} testID="terminal-table">
          <Text class="h-[16px] shrink-0 line-clamp-1 font-mono font-semibold text-foreground bg-muted px-2" testID="terminal-pane-list">
            {focusedPane() === "list" ? "▸" : " "} [{t("tui.pane_list")}]
          </Text>
          <Text class="h-[16px] shrink-0 line-clamp-1 font-mono font-semibold text-muted-foreground px-2">{formatRow()}</Text>
          <List ref={(value) => { list = value; }} each={rows()} keyExtractor={(entry) => entry.id} estimatedItemSize={terminalCell.height}
            class="flex-1 min-h-0" contentClass="px-2" accessibilityLabel={t("tui.table_label")}
            empty={<Text class="text-muted-foreground">{query() ? t("tui.no_matches") : !isConnected() && !taskOrder().length ? t("tui.offline_empty", { host: getDaemonHost() }) : t("tui.empty")}</Text>}>
            {(entry) => <CellButton selected={entry().id === selected()?.id} accessibilityLabel={entryTitle(entry())} testID={`terminal-row-${entry().id}`}
              onPress={() => { focusedId.set(entry().id); open(); }}>
              <Text class={`line-clamp-1 font-mono ${entry().id === selected()?.id ? "font-semibold text-primary-foreground" : "text-foreground"}`}>{formatRow(entry())}</Text>
            </CellButton>}
          </List>
        </View>
      }>{preview()}</If>
      <If when={dualPane()}><View class="flex-1 min-w-0 min-h-0 border-l border-border" testID="terminal-preview">{preview()}</View></If>
    </View>
    <If when={notice()}>{(message) => <CellToast message={fitCells(message(), columns())} onDismiss={() => notice.set(null)} />}</If>
    <Text class="line-clamp-1 h-[16px] shrink-0 bg-muted text-foreground" testID="terminal-keybar">
      {fitCells(`${t(cellWidth(t("tui.keybar")) + 7 <= columns() ? "tui.keybar" : "tui.keybar_compact")} Ctrl+C`, columns())}
    </Text>
    <If when={helpOpen()}><Dialog open title={t("tui.help_title")} testID="terminal-help" class="w-full max-h-full p-2"
      onClose={() => helpOpen.set(false)} onOpenChange={({ open: isOpen }) => { if (!isOpen) helpOpen.set(false); }}>
      <View class="gap-0 min-h-0">
      <Text class="font-mono text-foreground">{t("tui.help_move")}</Text>
      <Text class="font-mono text-foreground">{t("tui.help_open")}</Text>
      <Text class="font-mono text-foreground">{t("tui.help_pane")}</Text>
      <Text class="font-mono text-foreground">{t("tui.help_approve")}</Text>
      <Text class="font-mono text-foreground">{t("tui.help_scroll")}</Text>
      <Text class="font-mono text-foreground">{t("tui.help_pick")}</Text>
      <Text class="font-mono text-foreground">{t("tui.help_actions")}</Text>
      <Text class="font-mono text-foreground">{t("tui.help_filter")}</Text>
      <Text class="font-mono text-foreground">{t("tui.help_spaces")}</Text>
      <Text class="font-mono text-foreground">{t("tui.help_palette")}</Text>
      <Text class="font-mono text-foreground">{t("tui.help_exit")}</Text>
      </View>
      <CellButton label={t("tui.help_close")} onPress={() => helpOpen.set(false)} />
    </Dialog></If>
    <If when={paletteOpen()}><CommandPalette open onClose={() => paletteOpen.set(false)} onSelectBoard={switchBoard} onSelectSpace={switchSpace}
      taskId={selected()?.taskId} onCompare={() => batch(() => { detailOpen.set(true); focusedPane.set("detail"); })} /></If>
  </View>;
}
