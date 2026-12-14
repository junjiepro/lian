import { cleanup, computed, Image, platform, safeArea, Scroll, signal, Text, View, windowSize } from "nsh";
import { BackHandler, Haptics, Icon as TabIcon, isAvailable as isMobileHost, TabBar } from "nsh/mobile";
import { t } from "nsh/i18n";
import {
  activeBoard, activeDecisionTaskIds, activePanel, allBoards, allNodes, applyAppearancePreference,
  clearPickedArtifacts, closePanel, cloudSignOut, compareOpen, deliveredArtifacts, dismissTask,
  formatRelativeTime, getActiveBoardId, getActiveNodeFilter, getAppearancePreference, getCloudStatus, getNotificationPermission,
  getTaskSignal, invokeTaskAction, isAlertsEnabled, nodeHostname, openInspector, pickedArtifactIds,
  requestWaitingAlertsPermission, resolveDecision, selectBoard, selectedTask,
  setActiveNodeFilter, setWaitingAlertsEnabled, syncCloudNow, taskOrder, togglePanel,
  togglePickArtifact, waitingCount,
} from "../store/daemon";
import type { ArtifactItem } from "../store/types";
import { applyLocalePreference, getLocalePreference, localeSelectItems } from "../store/locale";
import {
  AlertDialog, Button, CheckboxField, ContextMeter, EmptyState, EvidenceWell, IconButton, LinkButton, Select, Sheet, StatusBadge, StatusDot,
  ProofCard, SwitchField, Tab, Tabs, ToastHost, ToolIcon, pushToast,
} from "../ui";
import { archiveArtifactsWithUndo, ArtifactPreview, type ArtifactCardProps } from "../widgets/ArtifactCard";
import { CompareBar, ContactComparePanel } from "../widgets/CompareBar";
import { DecisionCard, DecisionOptions } from "../widgets/DecisionCard";
import { DevelopingStrip } from "../widgets/DevelopingStrip";
import { TaskCompactCard } from "../widgets/TaskViews";
import { UpdateBanner } from "../widgets/UpdateBanner";

const nativeTabs = isMobileHost && (platform.os === "ios" || platform.os === "android");
function focusTask(id: string) { invokeTaskAction(id, "focus"); }
function haptic(kind: "success" | "error") {
  if (nativeTabs) { try { Haptics.notification(kind); } catch { /* Host may decline haptics. */ } }
}
const pendingDecisions = new Set<string>();
/** Both card previews and the full Inspector must confirm dangerous options before relaying. */
async function resolve(decisionId: string, optionId: string): Promise<void> {
  if (pendingDecisions.has(decisionId)) return;
  const taskId = taskOrder().find((id) => getTaskSignal(id)?.().decision?.id === decisionId);
  const prompt = taskId ? getTaskSignal(taskId)?.().decision : null;
  const option = prompt?.options.find((item) => item.id === optionId);
  if (!taskId || !option) throw new Error("Decision is no longer available.");
  pendingDecisions.add(decisionId);
  try {
    if (option.danger) {
      const confirmation = await AlertDialog.show({
        title: t("mobile.confirm_danger_title"), description: t("mobile.confirm_danger_body", { label: option.label }),
        actions: [{ id: "cancel", label: t("common.cancel"), role: "cancel" },
          { id: "confirm", label: t("mobile.confirm_action"), role: "destructive" }],
      });
      if (confirmation.action !== "confirm") return;
      if (getTaskSignal(taskId)?.().decision !== prompt) return;
    }
    const result = await resolveDecision(decisionId, optionId);
    haptic(result.ok ? "success" : "error");
    if (!result.ok) throw new Error(result.message);
    // Relay acceptance is not confirmation that the remote host executed it.
    pushToast({ message: result.message, kind: "info" });
  } finally { pendingDecisions.delete(decisionId); }
}

function MobileCloudSettings() {
  return <View class="gap-4">
    <Text role="header" class="text-base font-semibold text-foreground">{t("cloud.title")}</Text>
    <Text class="text-base text-foreground">{getCloudStatus()?.email ?? t("cloud.signed_in")}</Text>
    <Text class="text-sm text-muted-foreground">{getCloudStatus()?.supabase_url}</Text>
    <StatusBadge status={getCloudStatus()?.realtime_connected ? "running" : "idle"} label={getCloudStatus()?.realtime_connected ? t("cloud.realtime_live") : t("cloud.polling_fallback")} />
    <Text class="text-sm text-muted-foreground">{t("cloud.last_sync", { time: getCloudStatus()?.last_sync_at
      ? formatRelativeTime(getCloudStatus()!.last_sync_at!) : "—" })}</Text>
    <If when={getCloudStatus()?.last_error}><Text role="alert" class="text-base text-status-failed">
      {t("mobile.sync_error", { error: getCloudStatus()?.last_error ?? "" })}
    </Text></If>
    <SwitchField label={t("mobile.waiting_alerts_toggle")} checked={isAlertsEnabled()} onChange={(enabled) => void setWaitingAlertsEnabled(enabled)} />
    <If when={getNotificationPermission() !== "granted"}><Button label={t("mobile.request_permission")} onPress={() => void requestWaitingAlertsPermission()} /></If>
    <Text role="header" class="text-base font-semibold text-foreground">{t("appearance.title")}</Text>
    <Select items={[{ value: "system", title: t("appearance.system") }, { value: "light", title: t("appearance.light") }, { value: "dark", title: t("appearance.dark") }]}
      value={getAppearancePreference()} accessibilityLabel={t("appearance.title")} onChange={(value) => {
        if (value === "system" || value === "light" || value === "dark") applyAppearancePreference(value);
      }} />
    <Text role="header" class="text-base font-semibold text-foreground">{t("locale.label")}</Text>
    <Select items={localeSelectItems()} value={getLocalePreference()} accessibilityLabel={t("locale.label")}
      onChange={(value) => { if (value === "system" || value === "en" || value === "zh-CN") applyLocalePreference(value); }} />
    <View class="gap-2"><Button label={t("cloud.sync_now")} icon="refresh-cw" onPress={() => void syncCloudNow()} /><Button label={t("cloud.sign_out")} variant="ghost" onPress={() => void cloudSignOut()} /></View>
  </View>;
}

/** Cloud gallery shares the proof preview, but never exposes local Handoff/LCP menus. */
export function CloudArtifactCard(props: ArtifactCardProps) {
  const archiving = signal(false);
  const pick = () => props.onTogglePick?.(props.artifact.id);
  const archive = async () => {
    if (archiving()) return;
    archiving.set(true);
    try { await archiveArtifactsWithUndo([props.artifact.id]); }
    finally { archiving.set(false); }
  };
  return <ProofCard selected={props.picked || props.focused} compact={props.compact}
    testID={`artifact-${props.artifact.id}`} accessibilityLabel={props.artifact.title} class="min-w-0 shrink-0"
    frameBar={<><CheckboxField label={t("artifact.pick")} checked={!!props.picked} onChange={pick} /><ToolIcon sourceId={props.task.source_id} />
      <Text class="flex-1 min-w-0 font-mono text-xs text-muted-foreground line-clamp-1">{props.task.telemetry?.git_branch || props.task.source_id}</Text>
      <If when={props.task.telemetry?.context_used_tokens != null && (props.task.telemetry?.context_max_tokens ?? 0) > 0}>
        <View class="w-24 shrink-0"><ContextMeter value={props.task.telemetry!.context_used_tokens! / props.task.telemetry!.context_max_tokens! * 100} /></View>
      </If></>}>
    <ArtifactPreview artifact={props.artifact} compact={props.compact} />
    <Text role="header" class="text-base font-semibold text-foreground line-clamp-2">{props.artifact.title}</Text>
    <Text class="text-sm text-foreground-secondary line-clamp-3">{props.artifact.summary}</Text>
    <View class="flex-row flex-wrap items-center gap-2">
      <Button label={t("common.inspect")} icon="eye" size="sm" variant="primary" onPress={() => props.onInspect?.(props.task.id)} />
      <If when={/^https?:\/\//i.test(props.artifact.uri ?? "")}><LinkButton label={t("artifact.open")} href={props.artifact.uri!} /></If>
      <Button label={t(props.picked ? "artifact.picked" : "artifact.pick")} icon="check" size="sm" selected={props.picked} onPress={pick} />
      <Button label={t("cloud.remote_terminal_focus")} icon="terminal" size="sm" onPress={() => props.onFocusTerminal?.(props.task.id)} />
      <IconButton icon="archive" accessibilityLabel={t("artifact.archive")} loading={archiving()} onPress={() => void archive()} />
    </View>
  </ProofCard>;
}

function cloudImage(value: unknown): string | undefined {
  return typeof value === "string" && /^(https?:\/\/|data:image\/)/i.test(value) ? value : undefined;
}
function MobileArtifactDetails(props: { artifact: ArtifactItem }) {
  const archiving = signal(false);
  const failedImage = signal<string | null>(null);
  const image = () => cloudImage(props.artifact.preview?.image_path)
    ?? (props.artifact.kind === "screenshot" ? cloudImage(props.artifact.uri) : undefined);
  // Unlike gallery previews, the Inspector never clamps or slices evidence/content.
  const preview = computed(() => Object.entries(props.artifact.preview ?? {}).filter(([key, value]) => key !== "image_path" || !cloudImage(value))
    .map(([key, value]) => ({ key, text: typeof value === "string" ? value : JSON.stringify(value, null, 2) })));
  const archive = async () => {
    if (archiving()) return;
    archiving.set(true);
    try { haptic(await archiveArtifactsWithUndo([props.artifact.id]) ? "success" : "error"); }
    finally { archiving.set(false); }
  };
  return <View class="gap-3 border-t border-border pt-4">
    <Text role="header" class="text-base font-semibold text-foreground">{props.artifact.title}</Text>
    <Text class="text-base text-foreground-secondary select-text">{props.artifact.summary}</Text>
    <If when={image() && failedImage() !== image()}><Image src={image()} accessibilityLabel={props.artifact.title}
      fadeDuration={0} class="w-full h-64 rounded-(--radius)" style={{ objectFit: "contain" }} onError={() => failedImage.set(image() ?? null)} /></If>
    <If when={props.artifact.kind === "screenshot" && (!image() || failedImage() === image())}>
      <Text class="text-base text-muted-foreground">{t("artifact.preview_unavailable")}</Text>
    </If>
    <Each of={preview()} key={(entry) => entry.key}>{(entry) => <EvidenceWell>
      <Text class="text-sm text-muted-foreground">{entry().key}</Text>
      <Text class="text-base text-foreground-secondary select-text">{entry().text}</Text>
    </EvidenceWell>}</Each>
    <If when={props.artifact.uri}>{(uri) => <If when={/^https?:\/\//i.test(uri())}
      else={<Text class="text-base text-muted-foreground select-text">{uri()}</Text>}>
      <LinkButton label={t("artifact.open")} href={uri()} />
    </If>}</If>
    <Button label={t("artifact.archive")} icon="archive" loading={archiving()} onPress={() => void archive()} />
  </View>;
}

function MobileInspector() {
  const failedEvidence = signal<string | null>(null);
  return <If when={selectedTask()} else={<Text class="text-base text-muted-foreground">{t("view.no_widget_items")}</Text>}>{(task) => <View class="gap-3">
    <View class="flex-row items-center gap-2"><ToolIcon sourceId={task().source_id} /><Text role="header" class="flex-1 text-base font-semibold text-foreground">{task().title}</Text></View>
    <StatusBadge status={task().status} label={task().badge} />
    <Text class="text-sm text-muted-foreground">@{nodeHostname(task().node_id) ?? task().node_id}</Text>
    <If when={task().decision} else={<Text class="text-base text-foreground select-text">{task().summary}</Text>}>{(decision) => <View class="gap-3">
      <Text role="header" class="text-base font-semibold text-foreground select-text">{decision().question}</Text>
      <If when={decision().evidence}><EvidenceWell><Text class="text-base text-foreground-secondary select-text">{decision().evidence}</Text></EvidenceWell></If>
      <If when={cloudImage(decision().evidence_image) && failedEvidence() !== decision().evidence_image}>
        <Image src={cloudImage(decision().evidence_image)} accessibilityLabel={decision().question} fadeDuration={0}
          class="w-full h-64 rounded-(--radius)" style={{ objectFit: "contain" }} onError={() => failedEvidence.set(decision().evidence_image ?? null)} />
      </If>
      <If when={decision().evidence_image && (!cloudImage(decision().evidence_image) || failedEvidence() === decision().evidence_image)}>
        <Text class="text-base text-muted-foreground">{t("artifact.preview_unavailable")}</Text>
      </If>
      <DecisionOptions decision={decision()} onResolve={resolve} />
    </View>}</If>
    <View class="gap-2"><Button label={t("cloud.remote_terminal_focus")} icon="terminal" onPress={() => focusTask(task().id)} />
      <Button label={t("mobile.rerun")} icon="refresh-cw" onPress={() => invokeTaskAction(task().id, "rerun")} />
      <Button label={t("inspector.dismiss")} icon="x" variant="ghost" onPress={() => dismissTask(task().id)} /></View>
    <Each of={task().artifacts?.filter((artifact) => !artifact.archived) ?? []} key={(artifact) => artifact.id}>{(artifact) =>
      <MobileArtifactDetails artifact={artifact()} />
    }</Each>
  </View>}</If>;
}

// Lucide paths, matching the app's SVG action icon family (no platform glyph names).
const tabSvg = (paths: string) => `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">${paths}</svg>`;
const inboxSvg = tabSvg('<path d="M22 12h-6l-2 3h-4l-2-3H2m20 0-3-9H5l-3 9v8h20Z"/>');
const deliveredSvg = tabSvg('<path d="m12 3 10 5-10 5L2 8Zm-10 9 10 5 10-5M2 16l10 5 10-5"/>');
const boardsSvg = tabSvg('<path d="M3 7h18v13H3Zm0 0V4h6l3 3"/>');

/** Native hosts use system tabs; phone browsers get real touch-sized app Tabs. */
export function MobileCompanion() {
  const tab = signal(0);
  const tablet = computed(() => nativeTabs && platform.os === "android" && windowSize().width >= 768);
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
  const switchTab = (index: number) => { if (nativeTabs) { try { Haptics.selection(); } catch { /* Optional. */ } } tab.set(index); };
  if (platform.os === "android" && nativeTabs) cleanup(BackHandler.on("press", () => {
    if (activePanel() !== "none") { closePanel(); return true; }
    if (compareOpen()) { compareOpen.set(false); return true; }
    if (tab() !== 0) { tab.set(0); return true; }
    clearPickedArtifacts();
    return false;
  }));
  const inspectComparedTask = (id: string) => { compareOpen.set(false); openInspector(id); };
  const tabs = () => [
    { title: t("nav.inbox"), icon: <TabIcon svg={inboxSvg} />, badge: waitingCount() > 0 ? String(waitingCount()) : null },
    { title: t("nav.delivered"), icon: <TabIcon svg={deliveredSvg} /> },
    { title: t("mobile.tab_boards"), icon: <TabIcon svg={boardsSvg} /> },
  ];
  return <View class="flex-1 min-h-0 bg-background" style={{ paddingTop: safeArea().top, paddingLeft: safeArea().left, paddingRight: safeArea().right }}>
    <View class="flex-row flex-wrap items-center justify-between gap-2 border-b border-border px-4 py-2">
      <Text class="text-lg font-semibold text-foreground">{t("app.name")}</Text>
      <If when={waitingCount() > 0}><StatusBadge status="waiting_input" label={t("mobile.waiting_input")} /></If>
      <If when={getCloudStatus()?.last_error}><StatusBadge status="failed" label={t("cloud.sync_stale")} /></If>
      <IconButton icon="cloud" accessibilityLabel={t("dashboard.cloud")} onPress={() => togglePanel("cloud")} />
    </View>
    <UpdateBanner />
    <View class="flex-1 min-h-0 flex-row">
      <If when={tablet()}><Tabs orientation="vertical" accessibilityLabel="Navigation" class="flex-col w-32 justify-start">
        <Tab label={t("nav.inbox")} icon="inbox" selected={tab() === 0} onPress={() => switchTab(0)} />
        <Tab label={t("nav.delivered")} icon="layers" selected={tab() === 1} onPress={() => switchTab(1)} />
        <Tab label={t("mobile.tab_boards")} icon="folder" selected={tab() === 2} onPress={() => switchTab(2)} />
      </Tabs></If>
      <Scroll class="flex-1" contentClass="px-4 pb-6">
        <Text role="header" class="text-lg font-semibold text-foreground mt-4 mb-2.5">{tab() === 0 ? t("nav.inbox") : tab() === 1 ? t("nav.delivered") : t("mobile.tab_boards")}</Text>
        <If when={tab() === 0}>
          <Text role="header" class="text-base font-semibold text-foreground mt-4 mb-2.5">{t("lightbox.blocking_decisions")}</Text>
          <If when={decisions().length > 0} else={<EmptyState title={t("lightbox.no_decisions")} instruction={t("lightbox.no_decisions_instruction")} />}>
            <View class="gap-3"><Each of={decisions()}>{(id) => <If when={getTaskSignal(id())?.()}>{(task) => <View class="gap-2">
              <Text class="text-sm text-muted-foreground">{t("cloud.remote_terminal_focus")}</Text>
              <DecisionCard task={task()} onResolve={resolve} onFocusTerminal={focusTask} onInspect={openInspector} onMute={(taskId) => invokeTaskAction(taskId, "mute")} onDismiss={dismissTask} />
            </View>}</If>}</Each></View>
          </If>
          <DevelopingStrip onSelectTask={openInspector} onFocusTask={focusTask} />
        </If>
        <If when={tab() === 1}>
          <If when={artifacts().length > 0} else={<EmptyState title={t("lightbox.empty_title")} instruction={t("lightbox.empty_instruction")} />}>
            <View class="gap-3"><Each of={artifacts()} key={(artifact) => artifact.id}>{(artifact) =>
              <CloudArtifactCard artifact={artifact()} task={artifact().task} picked={pickedArtifactIds().includes(artifact().id)} onTogglePick={togglePickArtifact} onInspect={openInspector} onFocusTerminal={focusTask} />
            }</Each></View>
          </If>
        </If>
        <If when={tab() === 2}>
          <View class="flex-row flex-wrap gap-2"><Each of={allBoards()} key={(board) => board.id}>{(board) => <Button label={board().name} selected={getActiveBoardId() === board().id} onPress={() => selectBoard(board().id)} />}</Each></View>
          <View class="gap-3 mt-4"><Each of={boardIds()}>{(id) => <If when={getTaskSignal(id())?.()}>{(task) => <TaskCompactCard task={task()} />}</If>}</Each></View>
          <Text role="header" class="text-base font-semibold text-foreground mt-6 mb-2.5">{t("nodes.title")}</Text>
          <View class="gap-2"><Button label={t("dashboard.all_nodes")} selected={getActiveNodeFilter() === "all"} onPress={() => setActiveNodeFilter("all")} />
            <Each of={allNodes()} key={(node) => node.node_id}>{(node) => <Button variant="ghost" selected={getActiveNodeFilter() === node().node_id} accessibilityLabel={node().hostname} onPress={() => setActiveNodeFilter(node().node_id)} class="justify-start">
              <StatusDot status={node().online ? "running" : "idle"} /><Text class="text-base text-foreground">@{node().hostname}</Text>
            </Button>}</Each>
          </View>
          <View class="mt-6 border-t border-border pt-4"><MobileCloudSettings /></View>
        </If>
      </Scroll>
    </View>
    <If when={tab() === 1}><CompareBar onInspectTask={openInspector} /></If>
    <If when={!tablet()}><If when={nativeTabs} else={<View class="shrink-0 border-t border-border bg-background px-2 pt-2" style={{ paddingBottom: safeArea().bottom }}>
      <Tabs accessibilityLabel="Navigation" class="w-full min-h-12">
        <Tab label={t("nav.inbox")} icon="inbox" selected={tab() === 0} onPress={() => switchTab(0)} class="flex-1 min-h-12" />
        <Tab label={t("nav.delivered")} icon="layers" selected={tab() === 1} onPress={() => switchTab(1)} class="flex-1 min-h-12" />
        <Tab label={t("mobile.tab_boards")} icon="folder" selected={tab() === 2} onPress={() => switchTab(2)} class="flex-1 min-h-12" />
      </Tabs>
    </View>}><TabBar selectedIndex={tab()} onChange={({ index }) => switchTab(index)} items={tabs()} style={{ minHeight: platform.os === "android" ? 48 : 44 }} /></If></If>
    <Sheet open={compareOpen() && activePanel() === "none"} side="bottom" closeOnSwipe
      onOpenChange={({ open }) => { if (!open) compareOpen.set(false); }} accessibilityLabel={t("compare.title")} popupClass="w-full h-full max-h-full p-0 gap-0"
      footer={<Button label={t("common.close")} class="w-full" onPress={() => compareOpen.set(false)} />}>
      <If when={compareOpen()}><Scroll horizontal class="flex-1 min-h-0" contentStyle={{ width: Math.max(windowSize().width, pickedArtifactIds().length * 320), minWidth: Math.max(windowSize().width, pickedArtifactIds().length * 320) }}>
        <ContactComparePanel onInspectTask={inspectComparedTask} />
      </Scroll></If>
    </Sheet>
    <Sheet open={activePanel() !== "none"} side="bottom" closeOnSwipe onOpenChange={({ open }) => { if (!open) closePanel(); }}
      accessibilityLabel={activePanel() === "inspector" ? t("inspector.title") : t("cloud.title")} popupClass="w-full h-full max-h-full"
      footer={<Button label={t("dashboard.close")} onPress={closePanel} />}>
      <Scroll class="flex-1" contentClass="gap-3">
        <If when={activePanel() === "inspector"} else={<MobileCloudSettings />}><MobileInspector /></If>
      </Scroll>
    </Sheet>
    <ToastHost />
  </View>;
}
