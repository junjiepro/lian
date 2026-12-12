import { computed, keymap, List, platform, signal, Text, View, windowSize, type ListRef } from "nsh";
import { isAvailable as isDesktop } from "nsh/desktop";
import { t } from "nsh/i18n";
import {
  activeDecisionTaskIds, allBoards, allSpaces, selectSpace, getSelectedTaskId, compareOpen, deliveredArtifacts, focusNextWaiting,
  getTaskSignal, isSmartSetupAvailable, openInspector, openPanel, openSmartSetup, pickedArtifactIds, refreshAllSources, selectBoard, toggleHud,
} from "../store/daemon";
import { runDistill, runHandoff } from "../widgets/HandoffMenu";
import { applyLocalePreference, getLocalePreference } from "../store/locale";
import { Button, CellButton, Dialog, EmptyState, Icon, Kbd, SearchField, TextField, ToolIcon, pushToast, terminalCell, type IconName } from "../ui";

interface PaletteCommand {
  id: string;
  title: string;
  detail: string;
  icon: IconName;
  sourceId?: string;
  run: () => void;
}

export interface CommandPaletteProps {
  open: boolean;
  onClose: () => void;
  onSelectBoard?: (id: string) => void;
  onSelectSpace?: (id: string) => void;
  onOpenExplore?: () => void;
  taskId?: string;
  onCompare?: () => void;
}

/** Demand-mounted command search; native Dialog owns focus and dismissal. */
export function CommandPalette(props: CommandPaletteProps) {
  const query = signal("");
  const focusedId = signal<string | null>(null);
  let commandList: ListRef | undefined;
  const commands = computed<PaletteCommand[]>(() => {
    const quick: PaletteCommand[] = [
      { id: "focus", title: "Jump to waiting terminal", detail: "Deep Focus", icon: "terminal", run: () => {
        void focusNextWaiting().catch((error) => pushToast({ message: String(error), kind: "error" }));
      } },
      { id: "refresh", title: "Refresh all sources", detail: t("palette.actions"), icon: "refresh-cw", run: refreshAllSources },
      { id: "sources", title: "Open Sources & Plugins", detail: t("palette.actions"), icon: "sliders", run: () => openPanel("sources") },
      { id: "nodes", title: "Open Nodes & Mesh", detail: t("palette.actions"), icon: "server", run: () => openPanel("nodes") },
      { id: "cloud", title: "Open Supabase Cloud", detail: t("palette.actions"), icon: "cloud", run: () => openPanel("cloud") },
      { id: "language", title: "Switch language", detail: "English / 简体中文", icon: "command", run: () => applyLocalePreference(getLocalePreference() === "zh-CN" ? "en" : "zh-CN") },
    ];
    if (platform.idiom === "terminal") quick.splice(2, 3); // GUI panels have no terminal counterpart.
    if (isSmartSetupAvailable()) quick.push({ id: "smart-setup", title: t("onboarding.command"), detail: t("onboarding.command_detail"), icon: "sliders", run: openSmartSetup });
    if (isDesktop && platform.idiom !== "terminal") quick.splice(2, 0, {
      id: "hud", title: "Toggle Floating HUD", detail: t("palette.actions"), icon: "monitor", run: toggleHud,
    });
    if (pickedArtifactIds().length >= 2) quick.splice(2, 0, {
      id: "compare", title: "Compare selected artifacts", detail: t("compare.selected_count", { count: pickedArtifactIds().length }),
      icon: "columns", run: () => props.onCompare ? props.onCompare() : compareOpen.set(true),
    });
    if (platform.idiom !== "terminal") quick.push({ id: "explore", title: t("palette.open_explore"), detail: t("palette.spaces"), icon: "compass", run: () => props.onOpenExplore?.() });
    for (const id of activeDecisionTaskIds()) {
      const task = getTaskSignal(id)?.();
      if (task) quick.push({ id: `decision:${id}`, title: task.decision?.question || task.title,
        detail: `${t("decision.title")} · ${task.title}`, icon: "alert-triangle", sourceId: task.source_id,
        run: () => openInspector(id) });
    }
    for (const artifact of deliveredArtifacts()) quick.push({ id: `artifact:${artifact.id}`, title: artifact.title,
      detail: `${t("palette.artifacts")} · ${artifact.summary}`, icon: "eye", sourceId: artifact.task.source_id,
      run: () => openInspector(artifact.task_id) });
    for (const space of allSpaces()) quick.push({ id: `space:${space.manifest.id}`, title: space.manifest.name,
      detail: `${t("palette.spaces")} · ${space.manifest.tagline}`, icon: "layers", run: () => { selectSpace(space.manifest.id); props.onSelectSpace?.(space.manifest.id); } });
    const selectedId = props.taskId ?? getSelectedTaskId();
    const contextIds = selectedId ? [selectedId] : [...new Set([...activeDecisionTaskIds(), ...deliveredArtifacts().map((artifact) => artifact.task_id)])];
    for (const id of contextIds) {
      const task = getTaskSignal(id)?.();
      if (!task) continue;
      quick.push({ id: `distill:${id}`, title: t("capsule.distill_lcp"), detail: task.title, icon: "layers", sourceId: task.source_id,
        run: () => { void runDistill(id, task.space_id ?? undefined); } });
      quick.push({ id: `handoff:${id}`, title: t("actions.hand_off_to_tool", { tool: "Codex" }), detail: task.title, icon: "share-2", sourceId: task.source_id,
        run: () => { void runHandoff(id, "codex"); } });
    }
    for (const board of allBoards()) quick.push({ id: `board:${board.id}`, title: board.name,
      detail: t("palette.spaces"), icon: "layers", run: () => {
        selectBoard(board.id);
        props.onSelectBoard?.(board.id);
      } });
    return quick;
  });
  const matches = computed(() => {
    const terms = query().trim().toLowerCase().split(/\s+/).filter(Boolean);
    return commands().filter((command) => terms.every((term) => `${command.title} ${command.detail}`.toLowerCase().includes(term)));
  });
  const focusedIndex = () => Math.max(0, matches().findIndex((command) => command.id === focusedId()));
  const move = (delta: number) => {
    const list = matches();
    if (!list.length) return;
    const index = (focusedIndex() + delta + list.length) % list.length;
    focusedId.set(list[index].id);
    commandList?.scrollToIndex({ index, animated: false, viewPosition: 0.5 });
  };
  const run = (command?: PaletteCommand) => {
    if (!command) return;
    props.onClose();
    command.run();
  };
  keymap.bind("down", () => move(1), { when: "always", overFocused: true });
  keymap.bind("up", () => move(-1), { when: "always", overFocused: true });
  keymap.bind("enter", () => run(matches()[focusedIndex()]), { when: "always", overFocused: true });
  keymap.bind("escape", props.onClose, { when: "always" });

  if (platform.idiom === "terminal") return <Dialog open={props.open} onClose={props.onClose}
    onOpenChange={({ open }) => { if (!open) props.onClose(); }}
    title={t("palette.title")} testID="command-palette" class="w-full max-w-[720px] p-2 rounded-none"
    footer={<CellButton label={t("tui.palette_keys")} onPress={props.onClose} />}>
    <TextField density="cell" value={query()} onChange={(value) => { query.set(value); focusedId.set(null); }}
      accessibilityLabel={t("palette.search")} placeholder={t("palette.search_placeholder")}
      onSubmit={() => run(matches()[focusedIndex()])} autoFocus />
    <List ref={(list) => { commandList = list; }} each={matches()} keyExtractor={(command) => command.id}
      estimatedItemSize={terminalCell.height} style={{ height: Math.max(3, Math.min(12, Math.floor(windowSize().height / terminalCell.height) - 11)) * terminalCell.height }}
      accessibilityLabel={t("palette.title")} empty={<Text class="font-mono text-muted-foreground">{t("palette.no_matches")}</Text>}>
      {(command) => <CellButton accessibilityLabel={command().title} label={command().title}
        selected={matches()[focusedIndex()]?.id === command().id} onPress={() => run(command())} />}
    </List>
  </Dialog>;

  return <Dialog open={props.open} onClose={props.onClose} onOpenChange={({ open }) => { if (!open) props.onClose(); }}
    title={t("palette.title")} testID="command-palette" class="w-[560px]"
    footer={<><Kbd label="↑ ↓" /><Text class="text-xs text-muted-foreground">Move</Text><Kbd label="Enter" /><Text class="text-xs text-muted-foreground">Run</Text><Button label={t("dashboard.close")} size="xs" variant="ghost" onPress={props.onClose} /></>}>
    <SearchField value={query()} onChange={(value) => { query.set(value); focusedId.set(null); }}
      accessibilityLabel={t("palette.search")} placeholder={t("palette.search_placeholder")} onSubmit={() => run(matches()[focusedIndex()])} />
    <If when={matches().length > 0} else={<EmptyState title={t("palette.no_matches")} instruction={t("palette.no_matches_instruction")} />}>
      <List ref={(list) => { commandList = list; }} each={matches()} keyExtractor={(command) => command.id} estimatedItemSize={52} class="h-72"
        accessibilityLabel={t("palette.title")}>
        {(command) => <Button variant="ghost" accessibilityLabel={command().title} onPress={() => run(command())}
          selected={matches()[focusedIndex()]?.id === command().id}
          class={matches()[focusedIndex()]?.id === command().id ? "justify-start ring-2 ring-ring bg-primary-soft my-1 mx-1" : "justify-start my-1 mx-1"}>
          <If when={command().sourceId} else={<Icon name={command().icon} tone="muted-foreground" />}>
            <ToolIcon sourceId={command().sourceId} />
          </If>
          <View class="flex-1 min-w-0 gap-1">
            <Text class="text-sm text-foreground line-clamp-1">{command().title}</Text>
            <Text class="text-xs text-muted-foreground line-clamp-1">{command().detail}</Text>
          </View>
        </Button>}
      </List>
    </If>
  </Dialog>;
}
