import { batch, cleanup, computed, effect, keymap, List, Scroll, signal, Text, untracked, View, windowSize, type InputRef, type ListRef } from "nsh";
import { Application } from "nsh/desktop";
import { t } from "nsh/i18n";
import {
  activePanel, activeSpace, activeSpaceId, allBoards, allSpaces, clearPickedArtifacts, closePanel,
  deliveredArtifacts, distillTaskContext, fetchSpaces, getActionFeedback, getActiveBoardId, getDaemonHost, getDaemonToken,
  getSelectedTaskId, getTaskSignal, handoffTask, invokeTaskAction, nowTick, pickedArtifactIds, refreshAllSources,
  resolveDecision, runningCount, selectBoard, selectedTaskId, selectSpace, selectorMatches, spaceMatchesTask, taskOrder, togglePickArtifact,
} from "../store/daemon";
import type { ArtifactItem, TaskItem } from "../store/types";
import { CellButton, CellToast, Dialog, TextField, terminalCell } from "../ui";
import { CommandPalette } from "./CommandPalette";

interface TerminalEntry { id: string; taskId: string; artifactId?: string; }
interface TerminalTab { id: string; title: string; kind: "space" | "board"; }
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
  const filterOpen = signal(false);
  const filterEditing = signal(false);
  const query = signal("");
  const helpOpen = signal(false);
  const paletteOpen = signal(false);
  const pickedTasks = signal<string[]>([]);
  const notice = signal<string | null>(null);
  const pending = signal(false);
  let noticeTimer: ReturnType<typeof setTimeout> | undefined;
  let filter: InputRef | undefined;
  let list: ListRef | undefined;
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
  const selected = computed(() => rows().find((entry) => entry.id === focusedId()) ?? rows()[0] ?? null);
  const task = () => selected() ? getTaskSignal(selected()!.taskId)?.() ?? null : null;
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
    let budget = Math.max(0, columns() - cellWidth(`${t("app.name")} │ ${fixed} │ ${end}`) - 2);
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
  const reset = () => { focusedId.set(null); detailOpen.set(false); closePanel(); };
  const switchBoard = (id: string) => { batch(() => { selectSpace(null); selectBoard(id); view.set("board"); reset(); }); };
  const switchSpace = (id: string) => { batch(() => { selectSpace(id); view.set("space"); reset(); }); };
  const switchNumber = (number: number) => {
    if (helpOpen() || paletteOpen() || filterEditing()) return;
    if (number <= 2) batch(() => { selectSpace(null); view.set(number === 1 ? "inbox" : "delivered"); reset(); });
    else { const tab = tabs()[number - 3]; if (tab) (tab.kind === "space" ? switchSpace : switchBoard)(tab.id); }
  };
  const blocked = () => helpOpen() || paletteOpen() || filterEditing();
  const move = (delta: number) => {
    if (blocked()) return;
    const entries = rows();
    if (!entries.length) return;
    const at = Math.max(0, entries.findIndex((entry) => entry.id === selected()?.id));
    const index = (at + delta + entries.length) % entries.length;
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
  const approve = (optionId: string) => {
    const decision = task()?.decision;
    if (decision) void run(async () => { const result = await resolveDecision(decision.id, optionId); return result.message || t("decision.resolved"); });
  };
  const open = () => {
    if (blocked() || !selected()) return;
    selectedTaskId.set(selected()!.taskId);
    const decision = task()?.decision;
    const primary = decision?.options.find((option) => option.primary) ?? decision?.options[0];
    if (!selected()!.artifactId && primary && !primary.danger) approve(primary.id);
    else detailOpen.update((value) => !value);
  };
  const pick = () => {
    if (blocked() || !selected()) return;
    const entry = selected()!;
    if (!isPicked(entry) && pickCount() >= 3) { toast(t("compare.limit")); return; }
    if (entry.artifactId) togglePickArtifact(entry.artifactId);
    else pickedTasks.update((ids) => ids.includes(entry.taskId) ? ids.filter((id) => id !== entry.taskId) : [...ids, entry.taskId]);
  };
  const focus = () => { const current = previewTask(); if (!blocked() && current) invokeTaskAction(current.id, "focus"); };
  const handoff = (current = previewTask()) => {
    if (blocked() || !current) return;
    void run(async () => {
      const capsule = await distillTaskContext(current.id, current.space_id ?? activeSpaceId() ?? undefined);
      const result = await handoffTask({ capsule_id: capsule.id, target_agent: "codex", launch: false });
      if (!result.ok) throw new Error(result.message);
      return t("handoff.prepared", { tool: "Codex" });
    });
  };
  const escape = () => {
    if (helpOpen()) helpOpen.set(false);
    else if (paletteOpen()) paletteOpen.set(false);
    else if (filterOpen()) { filter?.blur(); batch(() => { query.set(""); filterOpen.set(false); }); }
    else if (detailOpen() || activePanel() !== "none") { detailOpen.set(false); closePanel(); }
    else { pickedTasks.set([]); clearPickedArtifacts(); }
  };
  const toggleHelp = () => { if (!paletteOpen() && !filterOpen()) helpOpen.update((value) => !value); };
  keymap.bind("j", () => move(1), { when: "notEditing", repeat: true });
  keymap.bind("k", () => move(-1), { when: "notEditing", repeat: true });
  keymap.bind("down", () => move(1), { when: "notEditing", overFocused: true, repeat: true });
  keymap.bind("up", () => move(-1), { when: "notEditing", overFocused: true, repeat: true });
  keymap.bind("enter", open, { when: "notEditing", overFocused: "pointer" });
  keymap.bind("space", pick, { when: "notEditing", overFocused: "pointer" });
  keymap.bind("f", focus, { when: "notEditing" });
  keymap.bind("h", () => handoff(), { when: "notEditing" });
  keymap.bind("/", () => { if (!helpOpen() && !paletteOpen()) { filterOpen.set(true); filter?.focus(); } }, { when: "notEditing" });
  keymap.bind("shift+/", toggleHelp, { when: "notEditing" });
  keymap.bind("mod+k", () => { helpOpen.set(false); filter?.blur(); paletteOpen.update((value) => !value); }, { when: "always" });
  keymap.bind("r", () => { if (!blocked()) refreshAllSources(); }, { when: "notEditing" });
  keymap.bind("escape", escape, { when: "always", overFocused: true });
  keymap.bind("q", () => Application.quit(), { when: "notEditing" });
  for (let number = 1; number <= 9; number += 1) keymap.bind(String(number), () => switchNumber(number), { when: "notEditing" });
  effect(() => { if (filterOpen() && !paletteOpen()) filter?.focus(); });
  effect(() => {
    terminalDetailVisible.set(Boolean(task()) && (dualPane() || detailOpen() || activePanel() === "inspector"));
  });
  effect(() => { const feedback = getActionFeedback(); if (feedback) untracked(() => toast(feedback.message)); });
  // Palette results share selectedTaskId/openInspector; translate them into the terminal detail surface.
  const previewTask = () => activePanel() === "inspector" && getSelectedTaskId() ? getTaskSignal(getSelectedTaskId()!)?.() ?? task() : task();
  const previewArtifact = () => selected()?.taskId === previewTask()?.id ? artifactOf(selected()!) : previewTask()?.artifacts?.find((artifact) => !artifact.archived);
  const formatRow = (entry?: TerminalEntry): string => {
    const width = Math.max(8, tableColumns() - 30);
    const item = entry ? getTaskSignal(entry.taskId)?.() : null;
    const mark = entry ? entry.artifactId || item?.status === "succeeded" ? "✓" : item?.decision || item?.status === "waiting_input" || item?.status === "failed" ? "!" : "●" : " ";
    return `${entry && entry.id === selected()?.id ? "▸" : " "} ${mark} ${entry && isPicked(entry) ? "✓" : " "} ${padCells(entry ? entryTitle(entry) : t("tui.title"), width)} ${padCells(item?.source_id ?? t("tui.source"), 11)} ${padCells(entry ? contextPercent(item) : "Ctx%", 4)} ${padCells(item ? age(item) : t("tui.age"), 5)}`;
  };
  const preview = () => <If when={previewTask()} else={<Text class="text-muted-foreground">{t("tui.select_instruction")}</Text>}>{(current) =>
    <Scroll class="flex-1 min-h-0" contentClass="px-2 gap-0" testID="terminal-detail">
      <Text class="line-clamp-2 font-semibold text-foreground">{current().title}</Text>
      <Text class="font-semibold text-foreground">{t("artifact.verdict")}</Text>
      <Text class="line-clamp-3 text-foreground">{previewArtifact()?.summary || current().summary || t("tui.no_verdict")}</Text>
      <If when={current().decision}>{(decision) => <>
        <Text class="font-semibold text-foreground">{t("decision.question")}</Text>
        <Text class="text-foreground" >{decision().question}</Text>
        <Text class="text-muted-foreground" >{decision().evidence}</Text>
        <Each of={decision().options} key={(option) => option.id}>{(option) => <CellButton label={`${option().primary ? "Enter " : ""}${option().label}`}
          disabled={pending()} onPress={() => { void run(async () => { const result = await resolveDecision(decision().id, option().id); return result.message; }); }} />}</Each>
      </>}</If>
      <Text class="font-semibold text-foreground">{t("artifact.title")}</Text>
      <Each of={current().artifacts?.filter((artifact) => !artifact.archived) ?? []} key={(artifact) => artifact.id}>{(artifact) => <>
        <Text class="text-foreground">{artifact().title}</Text>
        <Text class="line-clamp-2 text-muted-foreground">{artifact().summary}</Text>
        <If when={artifactEvidence(artifact())}><Text class="line-clamp-5 font-mono text-muted-foreground">{artifactEvidence(artifact())}</Text></If>
        <If when={artifact().uri}><Text class="line-clamp-2 text-muted-foreground">{artifact().uri}</Text></If>
      </>}</Each>
      <Text class="font-semibold text-foreground">{t("tui.telemetry")}</Text>
      <Text class="font-mono text-muted-foreground">Model: {current().telemetry?.model ?? "—"}</Text>
      <Text class="font-mono text-muted-foreground">Ctx%: {contextPercent(current())} · {t("tui.cost")}: {current().telemetry?.cost_usd != null ? `$${current().telemetry!.cost_usd!.toFixed(4)}` : "—"}</Text>
      <Text class="font-mono text-muted-foreground">{t("artifact.branch")}: {current().telemetry?.git_branch ?? "—"}</Text>
      <Text class="font-semibold text-foreground">{t("tui.actions")}</Text>
      <CellButton label={`f ${t("tui.focus")}`} onPress={() => invokeTaskAction(current().id, "focus")} />
      <CellButton label={`h ${t("tui.handoff")}`} disabled={pending()} onPress={() => handoff(current())} />
      <Each of={current().actions} key={(action) => action.id}>{(action) => <CellButton label={action().label} disabled={pending()}
        onPress={() => invokeTaskAction(current().id, action().id)} />}</Each>
      <If when={pickCount() > 0}><Text class="font-semibold text-foreground">{t("tui.compare_count", { count: pickCount() })}</Text>
        <Each of={pickedArtifactIds()}>{(id) => <Text class="text-muted-foreground">✓ {deliveredArtifacts().find((artifact) => artifact.id === id())?.title ?? id()}</Text>}</Each>
        <Each of={pickedTasks()}>{(id) => <Text class="text-muted-foreground">✓ {getTaskSignal(id())?.()?.title ?? id()}</Text>}</Each>
      </If>
      <Text class="text-muted-foreground">{t("tui.detail_back")}</Text>
    </Scroll>
  }</If>;

  return <View class="flex-1 min-w-0 min-h-0 bg-background" testID="terminal-dashboard" onLayout={({ bounds }) => measuredWidth.set(bounds.size.width)}>
    <View class="h-[16px] shrink-0 bg-muted" testID="terminal-topbar">
      <Text class="line-clamp-1 text-foreground">
        {t("app.name")} │ <Text testID="terminal-nav-inbox" class={view() === "inbox" ? "font-semibold bg-primary text-primary-foreground" : "text-foreground"}>[1] {t("nav.inbox")} ({inboxCount()})</Text>
        {" "}<Text testID="terminal-nav-delivered" class={view() === "delivered" ? "font-semibold bg-primary text-primary-foreground" : "text-foreground"}>[2] {t("nav.delivered")} ({deliveredCount()})</Text>
        <Each of={headerTabs().shown} key={(tab) => tab.key}>{(tab) => <Text class={tab().key === activeTab() ? "font-semibold bg-primary text-primary-foreground" : "text-foreground"}>{tab().text}</Text>}</Each>
        {" │ "}{headerTabs().end}
      </Text>
    </View>
    <If when={filterOpen()}><View class="h-[16px] shrink-0 flex-row bg-muted px-2" testID="terminal-filter">
      <Text class="text-foreground">/ </Text><TextField density="cell" ref={(input) => { filter = input; input.focus(); }}
        value={query()} onChange={query.set} accessibilityLabel={t("tui.filter_label")} placeholder={t("tui.filter_placeholder")}
        onFocus={() => filterEditing.set(true)} onBlur={() => filterEditing.set(false)} onSubmit={() => filter?.blur()} />
      <Text class="text-muted-foreground"> Esc</Text>
    </View></If>
    <View class="flex-1 min-h-0 min-w-0 flex-row">
      <If when={!dualPane() && (detailOpen() || activePanel() === "inspector")} else={
        <View class="min-w-0 min-h-0" style={{ width: dualPane() ? `${60}%` : "100%" }} testID="terminal-table">
          <Text class="line-clamp-1 font-mono font-semibold text-muted-foreground px-2">{formatRow()}</Text>
          <List ref={(value) => { list = value; }} each={rows()} keyExtractor={(entry) => entry.id} estimatedItemSize={terminalCell.height}
            class="flex-1 min-h-0" contentClass="px-2" accessibilityLabel={t("tui.table_label")}
            empty={<Text class="text-muted-foreground">{query() ? t("tui.no_matches") : t("tui.empty")}</Text>}>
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
    <Text class="line-clamp-1 h-[16px] shrink-0 bg-muted text-foreground" testID="terminal-keybar">{t(columns() >= 120 ? "tui.keybar" : "tui.keybar_compact")}</Text>
    <If when={helpOpen()}><Dialog open title={t("tui.help_title")} testID="terminal-help" class="w-full max-h-full p-2"
      onClose={() => helpOpen.set(false)} onOpenChange={({ open: isOpen }) => { if (!isOpen) helpOpen.set(false); }}>
      <Text class="font-mono text-foreground">{t("tui.help_move")}</Text>
      <Text class="font-mono text-foreground">{t("tui.help_open")}</Text>
      <Text class="font-mono text-foreground">{t("tui.help_pick")}</Text>
      <Text class="font-mono text-foreground">{t("tui.help_actions")}</Text>
      <Text class="font-mono text-foreground">{t("tui.help_filter")}</Text>
      <Text class="font-mono text-foreground">{t("tui.help_spaces")}</Text>
      <Text class="font-mono text-foreground">{t("tui.help_palette")}</Text>
      <Text class="font-mono text-foreground">{t("tui.help_exit")}</Text>
      <CellButton label={t("tui.help_close")} onPress={() => helpOpen.set(false)} />
    </Dialog></If>
    <If when={paletteOpen()}><CommandPalette open onClose={() => paletteOpen.set(false)} onSelectBoard={switchBoard} onSelectSpace={switchSpace}
      taskId={selected()?.taskId} onCompare={() => detailOpen.set(true)} /></If>
  </View>;
}
