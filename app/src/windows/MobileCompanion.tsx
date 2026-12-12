import { cleanup, computed, platform, safeArea, Scroll, signal, Text, View, windowSize } from "nsh";
import { BackHandler, Haptics, isAvailable as isMobileHost, TabBar } from "nsh/mobile";
import { t } from "nsh/i18n";
import {
  activeBoard, activeDecisionTaskIds, activePanel, allBoards, allNodes,
  clearPickedArtifacts, closePanel, cloudSignOut, compareOpen, deliveredArtifacts, dismissTask,
  getActiveBoardId, getActiveNodeFilter, getCloudStatus, getNotificationPermission,
  getTaskSignal, invokeTaskAction, isAlertsEnabled, nodeHostname, openInspector, pickedArtifactIds,
  requestWaitingAlertsPermission, resolveDecision, selectBoard, selectedTask,
  setActiveNodeFilter, setWaitingAlertsEnabled, syncCloudNow, taskOrder, togglePanel,
  togglePickArtifact, waitingCount,
} from "../store/daemon";
import { applyLocalePreference, getLocalePreference, localeSelectItems } from "../store/locale";
import {
  Button, EmptyState, Icon, IconButton, Select, Sheet, StatusBadge, StatusDot,
  SwitchField, Tab, Tabs, ToastHost, ToolIcon, pushToast,
} from "../ui";
import { archiveArtifactsWithUndo, ArtifactCard } from "../widgets/ArtifactCard";
import { CompareBar } from "../widgets/CompareBar";
import { DecisionCard } from "../widgets/DecisionCard";
import { DevelopingStrip } from "../widgets/DevelopingStrip";
import { TaskCompactCard } from "../widgets/TaskViews";
import { UpdateBanner } from "../widgets/UpdateBanner";

function focusTask(id: string) { invokeTaskAction(id, "focus"); }
const pendingDecisions = new Set<string>();
function resolve(decisionId: string, optionId: string) {
  if (pendingDecisions.has(decisionId)) return;
  pendingDecisions.add(decisionId);
  void resolveDecision(decisionId, optionId).then((result) => {
    if (isMobileHost) Haptics.notification(result.ok ? "success" : "error");
    pushToast({ message: result.ok ? t("decision.resolved") : result.message, kind: result.ok ? "success" : "error" });
  }).catch((error) => pushToast({ message: String(error), kind: "error" }))
    .finally(() => pendingDecisions.delete(decisionId));
}

function MobileCloudSettings() {
  return <View class="gap-4">
    <Text role="header" class="text-base font-semibold text-foreground">{t("cloud.title")}</Text>
    <Text class="text-sm text-foreground">{getCloudStatus()?.email ?? t("cloud.signed_in")}</Text>
    <Text class="text-sm text-muted-foreground">{getCloudStatus()?.supabase_url}</Text>
    <StatusBadge status={getCloudStatus()?.realtime_connected ? "running" : "idle"} label={getCloudStatus()?.realtime_connected ? t("cloud.realtime_live") : t("cloud.polling_fallback")} />
    <SwitchField label={t("mobile.waiting_alerts_toggle")} checked={isAlertsEnabled()} onChange={(enabled) => void setWaitingAlertsEnabled(enabled)} />
    <If when={getNotificationPermission() !== "granted"}><Button label={t("mobile.request_permission")} onPress={() => void requestWaitingAlertsPermission()} /></If>
    <Select items={localeSelectItems()} value={getLocalePreference()} accessibilityLabel="Language"
      onChange={(value) => { if (value === "system" || value === "en" || value === "zh-CN") applyLocalePreference(value); }} />
    <View class="gap-2"><Button label={t("cloud.sync_now")} icon="refresh-cw" onPress={() => void syncCloudNow()} /><Button label={t("cloud.sign_out")} variant="ghost" onPress={() => void cloudSignOut()} /></View>
  </View>;
}

/** Native outcome-first companion; system tabs/sheets, 44pt iOS / 48dp Android controls. */
export function MobileCompanion() {
  const tab = signal(0);
  const tablet = computed(() => platform.os === "android" && windowSize().width >= 768);
  const decisions = computed(() => activeDecisionTaskIds().filter((id) => {
    const task = getTaskSignal(id)?.();
    return task && (getActiveNodeFilter() === "all" || task.node_id === getActiveNodeFilter());
  }));
  const artifacts = computed(() => deliveredArtifacts().filter((artifact) => getActiveNodeFilter() === "all" || artifact.task.node_id === getActiveNodeFilter()));
  const boardIds = computed(() => taskOrder().filter((id) => {
    const task = getTaskSignal(id)?.();
    const board = activeBoard();
    if (!task || task.parent_id || (getActiveNodeFilter() !== "all" && task.node_id !== getActiveNodeFilter())) return false;
    if (!board || !board.widgets.length) return true;
    return board.widgets.some((widget) => widget.view_level !== "hidden"
      && (!widget.selector.source_ids.length || widget.selector.source_ids.some((source) => source === "*" || task.source_id.startsWith(source)))
      && (!widget.selector.node_ids.length || widget.selector.node_ids.some((node) => node === "*" || node === task.node_id))
      && (!widget.selector.statuses.length || widget.selector.statuses.includes(task.status))
      && (!widget.selector.kinds.length || widget.selector.kinds.some((kind) => kind === "*" || kind === task.kind))
      && widget.selector.tags.every((tag) => task.tags.includes(tag)));
  }));
  const switchTab = (index: number) => { if (isMobileHost) Haptics.selection(); tab.set(index); };
  if (platform.os === "android" && isMobileHost) cleanup(BackHandler.on("press", () => {
    if (activePanel() !== "none") { closePanel(); return true; }
    if (compareOpen()) { compareOpen.set(false); return true; }
    if (tab() !== 0) { tab.set(0); return true; }
    clearPickedArtifacts();
    return false;
  }));
  const archive = async (id: string) => {
    const ok = await archiveArtifactsWithUndo([id]);
    if (isMobileHost) Haptics.notification(ok ? "success" : "error");
  };
  const tabs = () => [
    { title: t("nav.inbox"), icon: platform.select({ ios: "tray", android: "android:ic_dialog_email" }), badge: waitingCount() > 0 ? String(waitingCount()) : null },
    { title: t("nav.delivered"), icon: platform.select({ ios: "square.stack", android: "android:ic_menu_gallery" }) },
    { title: "Boards", icon: platform.select({ ios: "square.grid.2x2", android: "android:ic_menu_agenda" }) },
  ];
  return <View class="flex-1 min-h-0 bg-background" style={{ paddingTop: safeArea().top, paddingLeft: safeArea().left, paddingRight: safeArea().right }}>
    <View class="flex-row items-center justify-between gap-2 border-b border-border px-4 py-2">
      <Text class="text-lg font-semibold text-foreground">{t("app.name")}</Text>
      <If when={waitingCount() > 0}><StatusBadge status="waiting_input" label={t("mobile.waiting_input")} /></If>
      <IconButton icon="cloud" accessibilityLabel={t("dashboard.cloud")} onPress={() => togglePanel("cloud")} />
    </View>
    <UpdateBanner />
    <View class="flex-1 min-h-0 flex-row">
      <If when={tablet()}><Tabs orientation="vertical" accessibilityLabel="Navigation" class="flex-col w-32 justify-start">
        <Tab label={t("nav.inbox")} icon="inbox" selected={tab() === 0} onPress={() => switchTab(0)} />
        <Tab label={t("nav.delivered")} icon="layers" selected={tab() === 1} onPress={() => switchTab(1)} />
        <Tab label="Boards" icon="folder" selected={tab() === 2} onPress={() => switchTab(2)} />
      </Tabs></If>
      <Scroll class="flex-1" contentClass="px-4 pb-6">
        <Text role="header" class="text-lg font-semibold text-foreground mt-4 mb-2.5">{tab() === 0 ? t("nav.inbox") : tab() === 1 ? t("nav.delivered") : "Boards"}</Text>
        <If when={tab() === 0}>
          <Text role="header" class="text-base font-semibold text-foreground mt-4 mb-2.5">{t("lightbox.blocking_decisions")}</Text>
          <If when={decisions().length > 0} else={<EmptyState title={t("lightbox.no_decisions")} instruction={t("lightbox.no_decisions_instruction")} />}>
            <View class="gap-3"><Each of={decisions()}>{(id) => <If when={getTaskSignal(id())?.()}>{(task) =>
              <DecisionCard task={task()} onResolve={resolve} onFocusTerminal={focusTask} onInspect={openInspector} onMute={(taskId) => invokeTaskAction(taskId, "mute")} onDismiss={dismissTask} />
            }</If>}</Each></View>
          </If>
          <DevelopingStrip onSelectTask={openInspector} onFocusTask={focusTask} />
        </If>
        <If when={tab() === 1}>
          <If when={artifacts().length > 0} else={<EmptyState title={t("lightbox.empty_title")} instruction={t("lightbox.empty_instruction")} />}>
            <View class="gap-3"><Each of={artifacts()} key={(artifact) => artifact.id}>{(artifact) =>
              <ArtifactCard artifact={artifact()} task={artifact().task} picked={pickedArtifactIds().includes(artifact().id)} onTogglePick={togglePickArtifact} onInspect={openInspector} onFocusTerminal={focusTask} />
            }</Each></View>
          </If>
          <CompareBar onInspectTask={openInspector} />
        </If>
        <If when={tab() === 2}>
          <View class="flex-row flex-wrap gap-2"><Each of={allBoards()} key={(board) => board.id}>{(board) => <Button label={board().name} selected={getActiveBoardId() === board().id} onPress={() => selectBoard(board().id)} />}</Each></View>
          <View class="gap-3 mt-4"><Each of={boardIds()}>{(id) => <If when={getTaskSignal(id())?.()}>{(task) => <TaskCompactCard task={task()} />}</If>}</Each></View>
          <Text role="header" class="text-base font-semibold text-foreground mt-6 mb-2.5">{t("nodes.title")}</Text>
          <View class="gap-2"><Button label={t("dashboard.all_nodes")} selected={getActiveNodeFilter() === "all"} onPress={() => setActiveNodeFilter("all")} />
            <Each of={allNodes()} key={(node) => node.node_id}>{(node) => <Button variant="ghost" selected={getActiveNodeFilter() === node().node_id} accessibilityLabel={node().hostname} onPress={() => setActiveNodeFilter(node().node_id)} class="justify-start">
              <StatusDot status={node().online ? "running" : "idle"} /><Text class="text-sm text-foreground">@{node().hostname}</Text>
            </Button>}</Each>
          </View>
          <View class="mt-6 border-t border-border pt-4"><MobileCloudSettings /></View>
        </If>
      </Scroll>
    </View>
    <If when={!tablet()}><TabBar selectedIndex={tab()} onChange={({ index }) => switchTab(index)} items={tabs()} style={{ minHeight: platform.os === "android" ? 48 : 44 }} /></If>
    <Sheet open={activePanel() !== "none"} side="bottom" closeOnSwipe onOpenChange={({ open }) => { if (!open) closePanel(); }} accessibilityLabel={activePanel() === "inspector" ? t("inspector.title") : t("cloud.title")}
      popupClass="max-h-full" footer={<Button label={t("dashboard.close")} onPress={closePanel} />}>
      <Scroll class="flex-1" contentClass="gap-3">
        <If when={activePanel() === "inspector" ? selectedTask() : null} else={<MobileCloudSettings />}>{(task) => <View class="gap-3">
          <View class="flex-row items-center gap-2"><ToolIcon sourceId={task().source_id} /><Text role="header" class="text-base font-semibold text-foreground">{task().title}</Text></View>
          <StatusBadge status={task().status} label={task().badge} />
          <Text class="text-sm text-muted-foreground">@{nodeHostname(task().node_id) ?? task().node_id}</Text>
          <Text class="text-base text-foreground">{task().decision?.question || task().summary}</Text>
          <View class="gap-2"><Button label={t("actions.jump_to_terminal")} icon="terminal" onPress={() => focusTask(task().id)} /><Button label="Rerun" icon="refresh-cw" onPress={() => invokeTaskAction(task().id, "rerun")} /><Button label={t("inspector.dismiss")} icon="x" variant="ghost" onPress={() => dismissTask(task().id)} /></View>
          <Each of={task().artifacts?.filter((artifact) => !artifact.archived) ?? []} key={(artifact) => artifact.id}>{(artifact) =>
            <View class="gap-2 border-t border-border pt-3"><Text class="text-base text-foreground">{artifact().title}</Text><Button label={t("artifact.archive")} icon="archive" onPress={() => void archive(artifact().id)} /></View>
          }</Each>
        </View>}</If>
      </Scroll>
    </Sheet>
    <ToastHost />
  </View>;
}
