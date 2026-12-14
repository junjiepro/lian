import { cleanup, computed, effect, keymap, LayoutAnimation, openUrl, platform, Scroll, signal, Text, untracked, View, windowSize, type JSX, type ViewRef, type ViewStyle } from "nsh";
import { isAvailable as isDesktop, Window } from "nsh/desktop";
import { t } from "nsh/i18n";
import { SUPABASE_URL_PLACEHOLDER } from "../store/cloud";
import {
  activeSpace, activeSpaceId, allSpaces, capsulesByTask, developingTaskIds, fetchSpaces, selectSpace, spaceMatchesTask,
  activeBoard, activeDecisionTaskIds, activePanel, addCliSource, addPeer, allBoards, allNodes, allPeers,
  allPlugins, allSources, artifactCount, childrenByParent, clearPickedArtifacts, clearRemoteBoardsView,
  cloudSignOut, compareOpen, daemonCloudAuth, daemonCloudLogout, daemonCloudSync, deliveredArtifacts,
  discoverCloudProject, fetchTaskRaw, formatRelativeTime, getActionFeedback, getActiveBoardId,
  getActiveNodeFilter, getCloudAuthError, getCloudProjectConfig, getCloudStatus, getDaemonHost, getLastError,
  getPairInfo, getRemoteBoards, getRemoteBoardsNodeId, getSelectedArtifactId, getSelectedTaskId, getTaskSignal, pickedArtifactIds,
  inspectNodeBoards, invokeTaskAction, isCloudAuthLoading, isCloudDiscoverLoading, isCloudMode,
  isConnected, isHudOpen, isWebLocalMode, nodeHostname, openInspector, closePanel, refreshAllSources,
  removePeer, selectBoard, selectedArtifact, selectedTask, selectorMatches, setActiveNodeFilter,
  setWidgetViewLevel, syncCloudNow, taskOrder, toggleHud, togglePanel, togglePickArtifact,
  togglePluginEnabled, toggleSourceEnabled, triggerRefresh, waitingCount,
  closeOnboarding, isSmartSetupAvailable, onboardingOpen, openSmartSetup,
  applyAppearancePreference, getAppearancePreference, localWebLocked, localWebUnlocking, localWebUnlockError, unlockLocalWeb,
} from "../store/daemon";
import { applyLocalePreference, getLocalePreference, localeSelectItems } from "../store/locale";
import type { ArtifactItem, SpaceRecord, ViewLevel, WidgetBinding } from "../store/types";
import {
  Button, ContextMeter, Dialog, EmptyState, EvidenceWell, Icon, IconButton, Kbd, LinkButton, Menu, MenuItem, motionDuration,
  prefersReducedMotion, SegmentedControl, Select, Sheet, StatusBadge, StatusDot,
  SwitchField, TextField, ToastHost, ToolIcon, Tooltip, pushToast, resolveIconName, type IconName,
} from "../ui";
import { ArtifactCard, ArtifactEvidence, InferredArtifactBadge } from "../widgets/ArtifactCard";
import { CompareBar, ContactComparePanel } from "../widgets/CompareBar";
import { DecisionCard, DecisionFocusIndicator, DecisionOptions, dismissDecisionTask, focusDecisionTask } from "../widgets/DecisionCard";
import { DevelopingStrip } from "../widgets/DevelopingStrip";
import { TaskBadgeCard, TaskCompactCard, TaskDetailCard } from "../widgets/TaskViews";
import { UpdateBanner } from "../widgets/UpdateBanner";
import { CommandPalette } from "./CommandPalette";
import { CloudArtifactCard } from "./MobileCompanion";
import { OnboardingWizard } from "./OnboardingWizard";
import { AiRemixDialog, CapabilityShield, ExploreView, reviewSpacePermissions } from "./ExploreView";
import { HandoffMenu, isHandoffPending, runDistill, runHandoff } from "../widgets/HandoffMenu";

/** App owns the subscription; this is demand, not another WS tier owner. */
export const inspectorTelemetryExpanded = signal(false);
export const dashboardDetailVisible = signal(false);

function animateLayout() {
  if (!prefersReducedMotion()) LayoutAnimation.configureNext(LayoutAnimation.create(motionDuration.panel, "easeOut", "opacity"));
}
function focusTask(id: string) { focusDecisionTask(id); }
function muteTask(id: string) { invokeTaskAction(id, "mute"); }

function RailRow(props: { icon: IconName; label: string; collapsed: boolean; selected?: boolean; count?: number; waiting?: boolean; pending?: boolean; disabled?: boolean; onPress: () => void }) {
  return <Button variant="ghost" size="sm" surface="sidebar" selected={props.selected} disabled={props.disabled} accessibilityLabel={props.label}
    tooltip={props.disabled ? <Tooltip label={t("cloud.local_only_feature")} /> : props.collapsed ? <Tooltip label={props.label} /> : undefined} onPress={props.onPress}
    class={`w-full min-w-0 ${props.collapsed ? "justify-center px-1" : "justify-start"} hover:bg-sidebar-hover active:bg-sidebar-selected selected:bg-sidebar-selected`}>
    <Icon name={props.icon} tone={props.waiting && (props.count ?? 0) > 0 ? "status-waiting" : "sidebar-foreground"} />
    <If when={!props.collapsed}><Text class="flex-1 text-sm text-sidebar-foreground line-clamp-1">{props.label}</Text></If>
    <If when={props.pending}><View class="size-1.5 rounded-full bg-status-waiting" accessibilityLabel={t("capability.exec_required")} /></If>
    <If when={(props.count ?? 0) > 0 && !props.collapsed}>
      <View class={`rounded-full px-1.5 py-0.5 ${props.waiting ? "bg-status-waiting-soft" : "bg-sidebar-selected"}`}>
        <Text class={`text-xs font-mono tabular-nums ${props.waiting ? "text-status-waiting" : "text-sidebar-foreground"}`}>{props.count}</Text>
      </View>
    </If>
  </Button>;
}

/** Reveal only a newly focused card; NSH resolves its ancestor Scroll after layout. */
function CanvasCard(props: { focused?: boolean; class?: string; style?: ViewStyle; children?: JSX.Element }) {
  let card: ViewRef | undefined;
  // A restored canvas may mount with an old focus; only keyboard focus changes reveal it.
  let previouslyFocused = !!props.focused;
  effect(() => {
    const focused = !!props.focused;
    if (focused && !previouslyFocused) card?.reveal({ vertical: "nearest", horizontal: "nearest", animated: !prefersReducedMotion() });
    previouslyFocused = focused;
  });
  return <View ref={(view) => { card = view; }} class={props.class} style={props.style}>{props.children}</View>;
}

function TaskAtLevel(props: { id: string; level: ViewLevel; focused?: boolean; space?: SpaceRecord }) {
  const task = () => {
    const item = getTaskSignal(props.id)?.();
    return item && (!props.space || spaceMatchesTask(props.space, item))
      && (!props.space || getActiveNodeFilter() === "all" || item.node_id === getActiveNodeFilter()) ? item : null;
  };
  return <If when={task()}>{(item) => <CanvasCard focused={props.focused} class={props.focused ? "rounded-(--radius) ring-2 ring-ring" : ""}>
    <If when={props.level === "badge"}><TaskBadgeCard task={item()} /></If>
    <If when={props.level === "compact"}><TaskCompactCard task={item()} /></If>
    <If when={props.level === "detail"}><TaskDetailCard task={item()} /></If>
  </CanvasCard>}</If>;
}

/** Match in the row: telemetry on one entity never rebuilds its siblings. */
function BoardTaskSlot(props: { id: string; widget: WidgetBinding; focusedId: string | null }) {
  const matches = () => {
    const item = getTaskSignal(props.id)?.();
    if (!item || (getActiveNodeFilter() !== "all" && item.node_id !== getActiveNodeFilter()) || !selectorMatches(props.widget.selector, item)) return false;
    if (!item.parent_id || !childrenByParent().get(item.parent_id)?.includes(props.id)) return true;
    const parent = getTaskSignal(item.parent_id)?.();
    return !parent || !selectorMatches(props.widget.selector, parent);
  };
  return <If when={matches()}><TaskAtLevel id={props.id} level={props.widget.view_level} focused={props.focusedId === props.id} /></If>;
}

function WidgetSection(props: { boardId: string; widget: WidgetBinding; focusedId: string | null }) {
  const title = () => props.widget.title_override || props.widget.selector.source_ids.join(", ") || props.widget.id;
  return <If when={props.widget.view_level !== "hidden"}>
    <View class="gap-2.5 pt-4">
      <View class="flex-row flex-wrap items-center justify-between gap-2">
        <Text role="header" class="text-sm font-semibold text-foreground">{title()}</Text>
        <SegmentedControl accessibilityLabel={`${title()} display level`} value={props.widget.view_level} size="xs"
          items={[{ value: "badge", label: t("view.badge") }, { value: "compact", label: t("view.compact") }, { value: "detail", label: t("view.detail") }]}
          onChange={(value) => setWidgetViewLevel(props.boardId, props.widget.id, value as ViewLevel)} />
      </View>
      <View class={props.widget.view_level === "badge" ? "flex-row flex-wrap gap-2" : "gap-2"}>
        <Each of={taskOrder()}>{(id) => <BoardTaskSlot id={id()} widget={props.widget} focusedId={props.focusedId} />}</Each>
      </View>
      <If when={taskOrder().length === 0}><Text class="text-sm text-muted-foreground">{t("view.no_widget_items")}</Text></If>
    </View>
  </If>;
}

function FullArtifactDialog(props: { artifact: ArtifactItem; onClose: () => void }) {
  keymap.bind("escape", props.onClose, { when: "always" });
  return <Dialog open title={t("palette.full_evidence_title")} description={props.artifact.title} testID="full-artifact-dialog"
    class="w-full max-w-5xl" onClose={props.onClose} onOpenChange={({ open }) => { if (!open) props.onClose(); }}
    footer={<Button label={t("common.close")} size="sm" variant="ghost" onPress={props.onClose} />}>
    <Scroll style={{ maxHeight: Math.max(160, windowSize().height - 180) }} contentClass="gap-3">
      <Text class="text-sm text-foreground-secondary select-text">{props.artifact.summary}</Text>
      <ArtifactEvidence artifact={props.artifact} />
    </Scroll>
  </Dialog>;
}

function LocalWebUnlock() {
  const token = signal("");
  const unlock = async () => { if (await unlockLocalWeb(token())) token.set(""); };
  return <View testID="local-web-unlock" class="gap-3 border-b border-border bg-card px-4 py-3">
    <Text role="header" class="text-base font-semibold text-foreground">{t("connection.unlock_required")}</Text>
    <TextField label={t("connection.daemon_token")} helper={t("connection.token_hint")} masked value={token()} onChange={token.set}
      onSubmit={() => void unlock()} loading={localWebUnlocking()} error={localWebUnlockError() ?? undefined} />
    <Button label={t("connection.unlock")} size="sm" variant="outline" loading={localWebUnlocking()} onPress={() => void unlock()} />
  </View>;
}

function Inspector() {
  const fullArtifactId = signal<string | null>(null);
  const loadingRaw = signal(false);
  const rawError = signal<string | null>(null);
  let rawRequest = 0;
  effect(() => {
    getSelectedTaskId();
    getSelectedArtifactId();
    untracked(() => {
      fullArtifactId.set(null);
      rawRequest += 1;
      inspectorTelemetryExpanded.set(false);
      loadingRaw.set(false);
      rawError.set(null);
    });
  });
  cleanup(() => { rawRequest += 1; inspectorTelemetryExpanded.set(false); });
  const loadRaw = async (id: string) => {
    const request = ++rawRequest;
    loadingRaw.set(true);
    rawError.set(null);
    try { await fetchTaskRaw(id); }
    catch (error) { if (request === rawRequest) rawError.set(String(error)); }
    finally { if (request === rawRequest) loadingRaw.set(false); }
  };
  const artifacts = () => selectedTask()?.artifacts?.filter((artifact) => !artifact.archived) ?? [];
  const telemetry = () => selectedTask()?.telemetry;
  const contextPercent = () => {
    const data = telemetry();
    return data?.context_max_tokens ? (data.context_used_tokens ?? 0) / data.context_max_tokens * 100 : 0;
  };
  return <If when={selectedTask()} else={<EmptyState title={t("inspector.task_unavailable")} instruction={t("inspector.select_another")} />}>{(task) =>
    <View class="gap-3">
      <View class="flex-row items-center gap-2"><ToolIcon sourceId={task().source_id} kind={task().kind} /><Text class="text-base font-semibold text-foreground flex-1">{task().title}</Text></View>
      <View class="flex-row flex-wrap items-center gap-2"><StatusBadge status={task().status} label={task().badge} /><Text class="text-xs text-muted-foreground">@{nodeHostname(task().node_id) ?? task().node_id}</Text></View>
      <Text role="header" class="text-sm font-semibold text-foreground">{t("artifact.verdict")}</Text>
      <Text class="text-sm text-foreground-secondary">{selectedArtifact()?.summary || task().decision?.question || artifacts()[0]?.summary || task().summary || t("inspector.no_outcome")}</Text>
      <If when={task().decision?.evidence}><EvidenceWell><Text class="text-sm text-foreground-secondary">{task().decision?.evidence}</Text></EvidenceWell></If>
      <DecisionFocusIndicator task={task()} />
      <If when={task().decision}>{(decision) => <DecisionOptions task={task()} decision={decision()} size="sm" />}</If>
      <If when={getSelectedArtifactId() && !selectedArtifact()}><Text class="text-sm text-muted-foreground">{t("palette.no_evidence")}</Text></If>
      <If when={selectedArtifact()}>{(artifact) => <View class="gap-2 border-t border-border pt-3">
        <Text role="header" class="text-base font-medium text-foreground">{artifact().title}</Text>
        <Button label={t("palette.view_full_evidence")} icon="eye" size="sm" variant="outline" onPress={() => fullArtifactId.set(artifact().id)} />
        <ArtifactEvidence artifact={artifact()} />
      </View>}</If>
      <If when={artifacts().length > 0}><Text role="header" class="text-sm font-semibold text-foreground">{t("palette.inspector_artifacts")}</Text></If>
      <Each of={artifacts()} key={(artifact) => artifact.id}>{(artifact) => <View class="gap-1 border-t border-border pt-2">
        <Button label={artifact().title} icon="eye" size="sm" variant="ghost" selected={getSelectedArtifactId() === artifact().id}
          class="justify-start" onPress={() => openInspector(task().id, artifact().id)} />
        <InferredArtifactBadge artifact={artifact()} />
        <Text class="text-xs text-muted-foreground">{artifact().summary}</Text>
      </View>}</Each>
      <If when={fullArtifactId() ? artifacts().find((artifact) => artifact.id === fullArtifactId()) : null}>{(artifact) =>
        <FullArtifactDialog artifact={artifact()} onClose={() => fullArtifactId.set(null)} />
      }</If>
      <If when={contextPercent() >= 80}><ContextMeter value={contextPercent()} /><Text class="text-xs text-status-waiting">{t("context.warning")}</Text></If>
      <View class="flex-row flex-wrap gap-2">
        <If when={!isCloudMode()}>
          <HandoffMenu taskId={task().id} spaceId={task().space_id ?? activeSpaceId() ?? undefined} />
          <Button label={t("capsule.distill_lcp")} icon="layers" size="sm" variant={contextPercent() >= 80 ? "outline" : "ghost"}
            loading={isHandoffPending(task().id)} onPress={() => void runDistill(task().id, task().space_id ?? activeSpaceId() ?? undefined)} />
        </If>
        <Button label={t(isCloudMode() ? "cloud.remote_terminal_focus" : "actions.jump_to_terminal")} icon="terminal" size="sm" onPress={() => focusTask(task().id)} />
        <Button label={t("palette.rerun")} icon="refresh-cw" size="sm" variant="ghost" onPress={() => invokeTaskAction(task().id, "rerun")} />
        <Button label={t("decision.mute")} icon="bell-off" size="sm" variant="ghost" onPress={() => muteTask(task().id)} />
        <Button label={t(task().decision ? "decision.dismiss_alert" : "inspector.dismiss")} icon="x" size="sm" variant="ghost" onPress={() => dismissDecisionTask(task().id)} />
      </View>
      <If when={capsulesByTask()[task().id]?.id ?? task().context_capsule_id}><Text class="text-xs text-muted-foreground font-mono select-text">
        {t("capsule.latest_id", { id: capsulesByTask()[task().id]?.id ?? task().context_capsule_id ?? "" })}
      </Text></If>
      <Button label={t("inspector.process_telemetry")} icon={inspectorTelemetryExpanded() ? "chevron-down" : "chevron-right"}
        variant="ghost" size="sm" accessibilityState={{ expanded: inspectorTelemetryExpanded() }} class="justify-start border-t border-border"
        onPress={() => { animateLayout(); inspectorTelemetryExpanded.update((expanded) => !expanded); }} />
      <If when={inspectorTelemetryExpanded()}><View class="gap-3" testID="inspector-telemetry">
        <View class="gap-1"><Text class="text-xs text-muted-foreground">{t("inspector.model")}</Text><Text class="text-sm text-foreground-secondary">{telemetry()?.model ?? t("inspector.not_reported")}</Text></View>
        <ContextMeter value={contextPercent()} />
        <View class="gap-1"><Text class="text-xs text-muted-foreground">{t("inspector.cost")}</Text><Text class="text-sm text-foreground-secondary font-mono tabular-nums">{telemetry()?.cost_usd != null ? `$${telemetry()!.cost_usd!.toFixed(4)}` : t("inspector.not_reported")}</Text></View>
        <View class="gap-1"><Text class="text-xs text-muted-foreground">{t("inspector.cache_hit")}</Text><Text class="text-sm text-foreground-secondary font-mono tabular-nums">{telemetry()?.cache_hit_ratio != null ? `${Math.round(telemetry()!.cache_hit_ratio! * 100)}%` : t("inspector.not_reported")}</Text></View>
        <View class="gap-1"><Text class="text-xs text-muted-foreground">{t("inspector.branch")}</Text><Text class="text-sm text-foreground-secondary font-mono">{telemetry()?.git_branch ?? t("inspector.not_reported")}</Text></View>
        <Text role="header" class="text-sm font-medium text-foreground">{t("inspector.terminal_hint")}</Text>
        <EvidenceWell><Text class="text-xs text-muted-foreground font-mono select-text">{JSON.stringify(telemetry()?.terminal_hint ?? {}, null, 2)}</Text></EvidenceWell>
        <Each of={task().metrics} key={(metric) => metric.label}>{(metric) => <View class="flex-row items-center justify-between gap-2">
          <Text class="text-xs text-muted-foreground">{metric().label}</Text><Text class="text-xs text-foreground font-mono tabular-nums">{metric().value} {metric().unit ?? ""}</Text>
        </View>}</Each>
        <Button label={t("inspector.load_raw")} size="sm" variant="outline" loading={loadingRaw()} onPress={() => void loadRaw(task().id)} />
        <If when={rawError()}><Text class="text-xs text-status-failed">{rawError()}</Text></If>
        <If when={task().raw !== undefined}><EvidenceWell><Text class="text-xs text-muted-foreground font-mono select-text">{task().raw ?? t("inspector.no_raw")}</Text></EvidenceWell></If>
      </View></If>
    </View>
  }</If>;
}

function SourcesPanel() {
  const id = signal(""); const name = signal(""); const command = signal("");
  const add = () => { addCliSource(id(), name(), command()); id.set(""); name.set(""); command.set(""); };
  return <View class="gap-4">
    <Text role="header" class="text-sm font-semibold text-foreground">{t("sources.collectors_heading")}</Text>
    <Each of={allSources()} key={(source) => source.id}>{(source) => <View class="gap-2 border-b border-border pb-3">
      <View class="flex-row items-center gap-2"><ToolIcon sourceId={source().id} kind={source().kind} /><Text class="flex-1 text-sm font-medium text-foreground">{source().name}</Text><Button label={t("sources.run")} icon="play" size="xs" variant="ghost" onPress={() => triggerRefresh(source().id)} /></View>
      <Text class="text-xs text-muted-foreground">{source().id} · {source().interval_ms / 1000}s</Text>
      <SwitchField label={source().enabled ? t("sources.on") : t("sources.off")} checked={source().enabled} onChange={() => toggleSourceEnabled(source().id)} />
    </View>}</Each>
    <If when={allSources().length === 0}><Text class="text-sm text-muted-foreground">{t("sources.empty")}</Text></If>
    <Text role="header" class="text-sm font-semibold text-foreground">{t("sources.plugins_heading")}</Text>
    <Each of={allPlugins()} key={(plugin) => plugin.id}>{(plugin) => <View class="gap-2 border-b border-border pb-3">
      <View class="flex-row items-center gap-2"><ToolIcon sourceId={plugin().id} /><Text class="text-sm font-medium text-foreground">{plugin().name}</Text></View>
      <Text class="text-xs text-muted-foreground">{plugin().kind} · v{plugin().version} · {t(plugin().running ? "sources.running" : "sources.stopped")}</Text>
      <If when={plugin().path}><Text class="text-xs text-muted-foreground font-mono select-text">{plugin().path}</Text></If>
      <If when={plugin().last_error}><Text class="text-xs text-status-failed">{plugin().last_error}</Text></If>
      <SwitchField label={t(plugin().enabled ? "sources.disable" : "sources.enable")} checked={plugin().enabled} onChange={(enabled) => togglePluginEnabled(plugin().id, enabled)} />
    </View>}</Each>
    <If when={!isCloudMode()}><View class="gap-2 border-t border-border pt-4">
      <Text role="header" class="text-sm font-semibold text-foreground">{t("sources.add_cli_heading")}</Text>
      <TextField label={t("sources.source_id")} value={id()} onChange={id.set} placeholder={t("sources.id_placeholder")} />
      <TextField label={t("sources.source_name")} value={name()} onChange={name.set} placeholder={t("sources.name_placeholder")} />
      <TextField label={t("sources.command")} value={command()} onChange={command.set} placeholder={t("sources.cmd_placeholder")} onSubmit={add} />
      <Button label={t("sources.add_button")} size="sm" disabled={!id().trim() || !name().trim() || !command().trim()} onPress={add} />
    </View></If>
  </View>;
}

function NodesPanel() {
  const name = signal(""); const address = signal(""); const code = signal(""); const ssh = signal("");
  const add = () => { addPeer(name(), address(), code(), ssh()); name.set(""); address.set(""); code.set(""); ssh.set(""); };
  return <View class="gap-4">
    <If when={isCloudMode() ? null : getPairInfo()}>{(pair) => <View class="gap-1.5">
      <Text role="header" class="text-sm font-semibold text-foreground">{t("nodes.pairing_heading")}</Text>
      <Text class="text-sm text-foreground font-mono select-text">{t("nodes.pair_code", { value: pair().pair_code })}</Text>
      <Text class="text-xs text-muted-foreground select-text">{pair().listen_addr}</Text>
      <Text class="text-xs text-muted-foreground font-mono select-text">{pair().public_key}</Text>
      <Text class="text-xs text-muted-foreground select-text">{pair().pair_uri}</Text>
    </View>}</If>
    <Text role="header" class="text-sm font-semibold text-foreground">{t("nodes.discovery")}</Text>
    <Text class="text-sm text-muted-foreground">{t("nodes.discovery_hint")}</Text>
    <Each of={allNodes()} key={(node) => node.node_id}>{(node) => <View class="gap-2 border-b border-border pb-3">
      <View class="flex-row items-center gap-2"><StatusDot status={node().online ? "running" : "idle"} /><Text class="text-sm font-medium text-foreground flex-1">{node().hostname}</Text><Text class="text-xs text-muted-foreground">{node().is_local ? t("nodes.local") : !node().permission || node().permission === "read" ? t("capability.read_only") : node().permission}</Text></View>
      <Text class="text-xs text-muted-foreground">{node().os}/{node().arch} · v{node().version}</Text>
      <View class="flex-row gap-2"><Button label={getActiveNodeFilter() === node().node_id ? t("nodes.filtered") : t("nodes.filter")} size="xs" variant="ghost" selected={getActiveNodeFilter() === node().node_id} onPress={() => setActiveNodeFilter(getActiveNodeFilter() === node().node_id ? "all" : node().node_id)} /><Button label={t("nodes.boards")} size="xs" variant="ghost" onPress={() => void inspectNodeBoards(node().node_id)} /></View>
    </View>}</Each>
    <If when={getRemoteBoardsNodeId()}><View class="gap-2">
      <View class="flex-row items-center justify-between"><Text role="header" class="text-sm font-medium text-foreground">{t("nodes.remote_boards", { host: nodeHostname(getRemoteBoardsNodeId()!) ?? getRemoteBoardsNodeId()! })}</Text><IconButton icon="x" size="xs" accessibilityLabel="Close remote boards" onPress={clearRemoteBoardsView} /></View>
      <Each of={getRemoteBoards()} key={(board) => board.id}>{(board) => <Text class="text-sm text-foreground">{board().name} · {t("nodes.widgets_count", { count: board().widgets.length })}</Text>}</Each>
    </View></If>
    <Text role="header" class="text-sm font-semibold text-foreground">{t("nodes.configured_peers")}</Text>
    <Each of={allPeers()} key={(peer) => peer.id}>{(peer) => <View class="flex-row items-center gap-2 border-b border-border pb-2">
      <View class="flex-1 min-w-0 gap-1"><Text class="text-sm text-foreground">{peer().name}</Text><Text class="text-xs text-muted-foreground">{peer().transport === "ssh_tunnel" ? `ssh://${peer().ssh_target}` : peer().address}</Text></View><IconButton icon="x" size="sm" accessibilityLabel={`Remove ${peer().name}`} onPress={() => removePeer(peer().id)} />
    </View>}</Each>
    <If when={!isCloudMode()}><View class="gap-2 border-t border-border pt-4">
      <Text role="header" class="text-sm font-semibold text-foreground">{t("nodes.pair_new_heading")}</Text>
      <TextField label={t("nodes.node_name")} value={name()} onChange={name.set} placeholder={t("nodes.peer_name_placeholder")} />
      <TextField label={t("nodes.node_address")} value={address()} onChange={address.set} placeholder={t("nodes.peer_url_placeholder")} />
      <TextField label={t("nodes.ssh_target")} value={ssh()} onChange={ssh.set} placeholder={t("nodes.peer_ssh_placeholder")} />
      <TextField label={t("nodes.code_label")} value={code()} onChange={code.set} placeholder={t("nodes.peer_code_placeholder")} onSubmit={add} />
      <Button label={t("nodes.connect_peer")} size="sm" disabled={!name().trim() || (!address().trim() && !ssh().trim())} onPress={add} />
    </View></If>
  </View>;
}

function CloudPanel() {
  const mode = signal("login"); const email = signal(""); const password = signal("");
  const webUrl = signal(getCloudProjectConfig().cloudWebUrl ?? "");
  const url = signal(getCloudProjectConfig().supabaseUrl); const key = signal(getCloudProjectConfig().anonKey);
  const manual = signal(false);
  const discover = async () => {
    const found = await discoverCloudProject(webUrl());
    if (found) { webUrl.set(found.cloudWebUrl); url.set(found.supabaseUrl); key.set(found.supabaseAnonKey); }
  };
  const submit = () => {
    void daemonCloudAuth(mode() === "signup" ? "signup" : "login", email(), password(), url(), key(), webUrl()).then((ok) => { if (ok) password.set(""); });
  };
  return <If when={getCloudStatus()?.authenticated} else={<View class="gap-3">
    <Text class="text-sm text-muted-foreground">{t("cloud.drawer_intro")}</Text>
    <SegmentedControl accessibilityLabel="Cloud account action" value={mode()} onChange={mode.set} items={[{ value: "login", label: t("cloud.sign_in") }, { value: "signup", label: t("cloud.sign_up") }]} />
    <TextField label={t("cloud.cloud_web_url")} value={webUrl()} onChange={webUrl.set} placeholder={t("cloud.cloud_web_url_placeholder")} keyboardType="url" autoCapitalize="none" autoCorrect={false} onSubmit={() => void discover()} />
    <Button label={isCloudDiscoverLoading() ? t("cloud.discovering") : t("cloud.discover_button")} icon="search" size="sm" loading={isCloudDiscoverLoading()} disabled={!webUrl().trim()} onPress={() => void discover()} />
    <If when={url()}><Text class="text-xs text-muted-foreground">{url()}</Text></If>
    <Button label={manual() ? t("cloud.hide") : t("cloud.manual_project_heading")} icon={manual() ? "chevron-down" : "chevron-right"} variant="ghost" size="sm" class="justify-start" onPress={() => manual.update((value) => !value)} />
    <If when={manual()}><View class="gap-2">
      <TextField label={t("cloud.supabase_url")} value={url()} onChange={url.set} placeholder={SUPABASE_URL_PLACEHOLDER} keyboardType="url" autoCapitalize="none" autoCorrect={false} />
      <TextField label={t("cloud.anon_key")} value={key()} onChange={key.set} placeholder={t("cloud.anon_key_optional")} autoCapitalize="none" autoCorrect={false} />
    </View></If>
    <TextField label={t("cloud.email")} value={email()} onChange={email.set} placeholder={t("cloud.email_placeholder")} keyboardType="email-address" autoCapitalize="none" autoCorrect={false} />
    <TextField label={t("cloud.password")} value={password()} onChange={password.set} placeholder={t("cloud.password_placeholder")} masked autoCapitalize="none" autoCorrect={false} onSubmit={submit} />
    <If when={getCloudAuthError()}><Text class="text-xs text-status-failed">{getCloudAuthError()}</Text></If>
    <Button label={mode() === "signup" ? t("cloud.submit_drawer_signup") : t("cloud.submit_drawer_login")} variant="primary" size="sm" loading={isCloudAuthLoading()} disabled={!email().trim() || password().length < 6 || (!webUrl().trim() && (!url().trim() || !key().trim()))} onPress={submit} />
  </View>}>
    <View class="gap-3">
      <Text class="text-base font-medium text-foreground">{getCloudStatus()?.email ?? t("cloud.signed_in")}</Text>
      <StatusBadge status={getCloudStatus()?.realtime_connected ? "running" : "idle"} label={getCloudStatus()?.realtime_connected ? t("cloud.realtime_live") : t("cloud.polling")} />
      <Text class="text-sm text-muted-foreground">{getCloudStatus()?.supabase_url}</Text>
      <If when={getCloudStatus()?.cloud_web_url}><LinkButton label={t("cloud.cloud_web_url")} href={getCloudStatus()!.cloud_web_url!} /></If>
      <Text class="text-xs text-muted-foreground">{t("cloud.nodes_summary", { count: getCloudStatus()?.cloud_node_count ?? allNodes().length })}</Text>
      <If when={getCloudStatus()?.last_sync_at}><Text class="text-xs text-muted-foreground">{t("cloud.last_sync", { time: formatRelativeTime(getCloudStatus()!.last_sync_at!) })}</Text></If>
      <If when={getCloudStatus()?.last_error}><Text class="text-xs text-status-failed">{getCloudStatus()?.last_error}</Text></If>
      <View class="flex-row gap-2"><Button label={t("cloud.sync_now")} icon="refresh-cw" size="sm" onPress={() => void (isCloudMode() ? syncCloudNow() : daemonCloudSync())} /><Button label={t("cloud.sign_out")} size="sm" variant="ghost" onPress={() => void (isCloudMode() ? cloudSignOut() : daemonCloudLogout())} /></View>
    </View>
  </If>;
}

function PanelContent() {
  const title = () => activePanel() === "sources" ? t("sources.title") : activePanel() === "nodes" ? t("nodes.title") : activePanel() === "cloud" ? t("cloud.title") : activePanel() === "settings" ? t("nav.settings") : t("inspector.title");
  return <View class="flex-1 min-h-0" testID={`panel-${activePanel()}`}>
    <View class="flex-row items-center justify-between gap-2 border-b border-border px-4 py-2">
      <Text role="header" class="text-base font-semibold text-foreground">{title()}</Text>
      <IconButton icon="x" size="sm" accessibilityLabel="Close panel" onPress={closePanel} />
    </View>
    <Scroll class="flex-1" contentClass="p-4">
      <If when={activePanel() === "inspector"}><Inspector /></If>
      <If when={activePanel() === "sources"}><If when={isCloudMode()} else={<SourcesPanel />}><Text class="text-sm text-muted-foreground">{t("cloud.local_only_feature")}</Text></If></If>
      <If when={activePanel() === "nodes"}><NodesPanel /></If>
      <If when={activePanel() === "cloud"}><CloudPanel /></If>
      <If when={activePanel() === "settings"}><View class="gap-3">
        <Text role="header" class="text-sm font-semibold text-foreground">{t("appearance.title")}</Text>
        <Select items={[{ value: "system", title: t("appearance.system") }, { value: "light", title: t("appearance.light") }, { value: "dark", title: t("appearance.dark") }]}
          value={getAppearancePreference()} accessibilityLabel={t("appearance.title")} onChange={(value) => {
            if (value === "system" || value === "light" || value === "dark") applyAppearancePreference(value);
          }} />
        <Text class="text-sm text-muted-foreground">{t(isCloudMode() ? "cloud.local_only_feature" : "onboarding.settings_hint")}</Text>
        <Button label={t("onboarding.command")} icon="sliders" size="sm" disabled={!isSmartSetupAvailable()}
          onPress={() => { closePanel(); openSmartSetup(); }} />
      </View></If>
    </Scroll>
  </View>;
}

/** Contact Lightbox Studio: outcomes own the canvas; healthy agents stay in the pinned strip. */
export function Dashboard() {
  const view = signal<"inbox" | "delivered" | "space" | "explore" | "board">("inbox");
  const measuredWidth = signal(0);
  const wide = computed(() => (measuredWidth() || Window.get("main")?.state()?.contentBounds.size.width || windowSize().width) >= 1040);
  const paletteOpen = signal(false);
  const focusedTaskId = signal<string | null>(null);
  const focusedArtifactId = signal<string | null>(null);
  // Cards, palette, tray and HUD all open the same Inspector selection.
  const commandTaskId = () => activePanel() === "inspector" ? getSelectedTaskId() : focusedTaskId();
  const level = signal<ViewLevel>("compact");
  const aiSpace = signal<SpaceRecord | null>(null);
  const spacesError = signal<string | null>(null);
  let alive = true;
  cleanup(() => { alive = false; });
  effect(() => {
    getDaemonHost();
    if (!isCloudMode()) untracked(() => { void fetchSpaces().catch((error) => { if (alive) spacesError.set(String(error)); }); });
  });
  const scopeMatches = (task: import("../store/types").TaskItem) => view() !== "space" || Boolean(activeSpace() && spaceMatchesTask(activeSpace()!, task));
  const decisionsOnly = () => view() === "space" && activeSpace()?.manifest.attention.mode === "decisions_only";
  const showLive = () => view() === "space" && Boolean(activeSpace()) && (activeSpace()!.manifest.attention.mode === "live_telemetry"
    || (!decisionsOnly() && !activeSpace()!.manifest.attention.quiet_while_running));
  const developing = computed(() => {
    const ids = developingTaskIds();
    if (view() !== "space" && getActiveNodeFilter() === "all") return ids;
    return ids.filter((id) => {
      const task = getTaskSignal(id)?.();
      return task && scopeMatches(task) && (getActiveNodeFilter() === "all" || task.node_id === getActiveNodeFilter());
    });
  });
  const titleBar = () => isDesktop ? Window.get("main")?.titleBar() : null;
  const decisions = computed(() => activeDecisionTaskIds().filter((id) => {
    const task = getTaskSignal(id)?.();
    return task && scopeMatches(task) && (getActiveNodeFilter() === "all" || task.node_id === getActiveNodeFilter());
  }));
  const visibleWaiting = computed(() => view() !== "space" && getActiveNodeFilter() === "all" ? waitingCount()
    : decisions().filter((id) => getTaskSignal(id)?.()?.status === "waiting_input").length);
  const artifacts = computed(() => decisionsOnly() ? [] : deliveredArtifacts().filter((artifact) =>
    (view() !== "space" || Boolean(activeSpace() && (artifact.space_id === activeSpaceId() || scopeMatches(artifact.task))))
    && (getActiveNodeFilter() === "all" || artifact.task.node_id === getActiveNodeFilter())));
  const genericIds = computed(() => decisionsOnly() || showLive() ? [] : taskOrder().filter((id) => {
    const task = getTaskSignal(id)?.();
    return task && scopeMatches(task) && task.status !== "running" && task.status !== "waiting_input" && !task.decision
      && !task.artifacts?.some((artifact) => !artifact.archived) && !task.parent_id
      && (getActiveNodeFilter() === "all" || task.node_id === getActiveNodeFilter());
  }));
  const sortedWidgets = computed(() => [...(activeBoard()?.widgets ?? [])].sort((a, b) => a.sort_order - b.sort_order));
  const boardIds = computed(() => taskOrder().filter((id) => {
    const task = getTaskSignal(id)?.();
    if (!task || (getActiveNodeFilter() !== "all" && task.node_id !== getActiveNodeFilter())) return false;
    const widgets = sortedWidgets().filter((widget) => widget.view_level !== "hidden");
    if (!sortedWidgets().length) return !task.parent_id;
    return widgets.some((widget) => selectorMatches(widget.selector, task)
      && (!task.parent_id || !getTaskSignal(task.parent_id)?.()
        || !selectorMatches(widget.selector, getTaskSignal(task.parent_id)!())));
  }));
  effect(() => dashboardDetailVisible.set(view() === "board"
    ? sortedWidgets().some((widget) => widget.view_level === "detail")
    : view() !== "explore" && (showLive() || (level() === "detail" && genericIds().length > 0))));
  cleanup(() => dashboardDetailVisible.set(false));
  const navTitle = () => view() === "space" ? activeSpace()?.manifest.name ?? t("space.title") : view() === "explore" ? t("nav.explore")
    : view() === "board" ? activeBoard()?.name ?? t("dashboard.boards") : view() === "delivered" ? t("nav.delivered") : t("nav.inbox");
  const resetFocus = () => { focusedTaskId.set(null); focusedArtifactId.set(null); };
  const switchBoard = (id: string) => { selectSpace(null); selectBoard(id); view.set("board"); resetFocus(); };
  const showView = (next: "inbox" | "delivered" | "explore") => {
    if (next === "explore" && isCloudMode()) { pushToast({ message: t("cloud.local_only_feature"), kind: "info" }); return; }
    selectSpace(null); view.set(next); resetFocus(); if (next === "explore") closePanel();
  };
  const switchSpace = (id: string) => { selectSpace(id); view.set("space"); resetFocus(); closePanel(); clearPickedArtifacts(); };
  const canvasEntries = (): { taskId: string; artifactId: string | null }[] => view() === "explore" ? [] : view() === "board"
    ? boardIds().map((taskId) => ({ taskId, artifactId: null }))
    : [
      ...(view() === "inbox" || view() === "space" ? decisions() : []).map((taskId) => ({ taskId, artifactId: null })),
      ...artifacts().map((artifact) => ({ taskId: artifact.task_id, artifactId: artifact.id })),
      ...genericIds().map((taskId) => ({ taskId, artifactId: null })),
      ...(showLive() ? taskOrder().filter((id) => { const task = getTaskSignal(id)?.(); return task && scopeMatches(task)
        && (getActiveNodeFilter() === "all" || task.node_id === getActiveNodeFilter()); }) : []).map((taskId) => ({ taskId, artifactId: null })),
    ];
  const move = (delta: number) => {
    if (onboardingOpen() || paletteOpen() || activePanel() !== "none" || compareOpen()) return;
    const entries = canvasEntries();
    if (!entries.length) return;
    const current = entries.findIndex((entry) => focusedArtifactId()
      ? entry.artifactId === focusedArtifactId() : entry.artifactId === null && entry.taskId === focusedTaskId());
    const next = current < 0 ? (delta > 0 ? 0 : entries.length - 1) : (current + delta + entries.length) % entries.length;
    focusedTaskId.set(entries[next].taskId);
    focusedArtifactId.set(entries[next].artifactId);
  };
  const escape = () => {
    if (onboardingOpen()) closeOnboarding();
    else if (paletteOpen()) paletteOpen.set(false);
    else if (activePanel() !== "none") closePanel();
    else if (compareOpen()) compareOpen.set(false);
    else clearPickedArtifacts();
  };
  keymap.bind("mod+k", () => { if (!onboardingOpen()) paletteOpen.update((open) => !open); }, { when: "always" });
  keymap.bind("j", () => move(1), { when: "notEditing", repeat: true });
  keymap.bind("k", () => move(-1), { when: "notEditing", repeat: true });
  keymap.bind("down", () => move(1), { when: "notEditing", repeat: true });
  keymap.bind("up", () => move(-1), { when: "notEditing", repeat: true });
  keymap.bind("space", () => { if (!onboardingOpen() && !paletteOpen() && activePanel() === "none" && focusedArtifactId()) togglePickArtifact(focusedArtifactId()!); }, { when: "notEditing", overFocused: "pointer" });
  keymap.bind("enter", () => { if (!onboardingOpen() && !paletteOpen() && activePanel() === "none" && focusedTaskId()) openInspector(focusedTaskId()!, focusedArtifactId()); }, { when: "notEditing", overFocused: "pointer" });
  keymap.bind("f", () => { if (!onboardingOpen() && !paletteOpen() && commandTaskId()) focusTask(commandTaskId()!); }, { when: "notEditing" });
  keymap.bind("h", () => { if (!isCloudMode() && !onboardingOpen() && !paletteOpen() && activePanel() === "none" && focusedTaskId()) void runHandoff(focusedTaskId()!, "codex"); }, { when: "notEditing" });
  keymap.bind("r", () => { if (!onboardingOpen() && !paletteOpen()) refreshAllSources(); }, { when: "notEditing" });
  keymap.bind("escape", escape, { when: "always" });
  for (let n = 1; n <= 9; n += 1) keymap.bind(String(n), () => {
    if (onboardingOpen() || paletteOpen()) return;
    if (n === 1) showView("inbox"); else if (n === 2) showView("delivered"); else if (allBoards()[n - 3]) switchBoard(allBoards()[n - 3].id);
  }, { when: "notEditing" });
  effect(() => {
    const feedback = getActionFeedback();
    if (feedback && !feedback.toast_shown) pushToast({ message: feedback.message, kind: !feedback.ok ? "error" : feedback.queued ? "info" : "success" });
  });

  return <View class="flex-1 min-w-0 min-h-0 flex-col bg-background" onLayout={({ bounds }) => measuredWidth.set(bounds.size.width)}>
    <View desktop={{ windowDrag: true }} class="h-[38px] shrink-0 flex-row items-center gap-3 border-b border-border bg-background px-4"
      style={{ paddingLeft: Math.max(16, titleBar()?.left ?? 0), paddingRight: Math.max(16, titleBar()?.right ?? 0) }}>
      <View class="flex-1 min-w-0 flex-row items-center gap-2.5">
        <Text class="text-sm font-semibold text-foreground shrink-0">{t("app.name")}</Text>
        <View class="h-3.5 w-px bg-border shrink-0" />
        <Text class="text-base font-semibold text-foreground line-clamp-1">{navTitle()}</Text>
        <If when={isWebLocalMode()}><Text class="rounded-full bg-muted px-2 py-0.5 text-xs text-muted-foreground">{t("dashboard.local_web")}</Text></If>
        <If when={isCloudMode()}><Text class="rounded-full bg-primary-soft px-2 py-0.5 text-xs text-primary">{t("cloud.mode_badge")}</Text></If>
      </View>
      <View desktop={{ windowDrag: false }} class="min-w-0" style={{ width: wide() ? 240 : 180 }}>
        <Button variant="secondary" size="xs" accessibilityLabel="Open Command Palette"
          class="w-full justify-between bg-card border border-input hover:bg-elevated hover:border-border-strong px-2.5"
          onPress={() => paletteOpen.set(true)}>
          <View class="flex-row items-center gap-2 flex-1 min-w-0">
            <Icon name="search" size="sm" tone="muted-foreground" />
            <Text class="text-xs text-muted-foreground line-clamp-1">{t("palette.search_short")}</Text>
          </View>
          <If when={platform.desktop}><Kbd label={platform.os === "macos" ? "⌘K" : "Ctrl+K"} /></If>
        </Button>
      </View>
      <View desktop={{ windowDrag: false }} class="flex-row items-center gap-2">
        <If when={pickedArtifactIds().length >= 2}><Button label={`${t("artifact.compare")} (${pickedArtifactIds().length})`} icon="columns" size="xs" onPress={() => compareOpen.set(true)} /></If>
        <If when={isDesktop && platform.idiom !== "terminal"}><Button label={isHudOpen() ? t("dashboard.hide_hud") : t("dashboard.float_hud")} icon="monitor" size="xs" variant="ghost" onPress={toggleHud} /></If>
      </View>
    </View>
    <View class="flex-1 min-w-0 min-h-0 flex-row">
    <View class="bg-sidebar text-sidebar-foreground border-r border-sidebar-border shrink-0" style={{ width: wide() ? 216 : 52 }}>
      <Scroll class="flex-1" contentClass={wide() ? "p-2 gap-1" : "p-1 gap-1"}>
        <RailRow icon="inbox" label={t("nav.inbox")} collapsed={!wide()} selected={view() === "inbox"} count={activeDecisionTaskIds().length} waiting onPress={() => showView("inbox")} />
        <RailRow icon="layers" label={t("nav.delivered")} collapsed={!wide()} selected={view() === "delivered"} count={artifactCount()} onPress={() => showView("delivered")} />
        <If when={wide()}><Text class="mt-6 mb-2.5 px-2 text-sm text-sidebar-muted">{t("nav.spaces")}</Text></If>
        <Each of={allSpaces()} key={(space) => space.manifest.id}>{(space) => <RailRow icon={resolveIconName(space().manifest.icon)} label={space().manifest.name}
          collapsed={!wide()} selected={view() === "space" && activeSpaceId() === space().manifest.id} pending={space().pending_exec.length > 0}
          onPress={() => switchSpace(space().manifest.id)} />}</Each>
        <RailRow icon="compass" label={t("nav.explore")} collapsed={!wide()} selected={view() === "explore"} disabled={isCloudMode()} onPress={() => showView("explore")} />
        <If when={wide() && isCloudMode()}><Text class="px-2 text-xs text-sidebar-muted">{t("cloud.local_only_feature")}</Text></If>
        <If when={wide() && allBoards().length > 0}><Text class="mt-4 mb-2 px-2 text-sm text-sidebar-muted">{t("dashboard.boards")}</Text></If>
        <Each of={allBoards()} key={(board) => board.id}>{(board) => <RailRow icon="folder" label={board().name} collapsed={!wide()} selected={view() === "board" && getActiveBoardId() === board().id} onPress={() => switchBoard(board().id)} />}</Each>
      </Scroll>
      <View class="gap-1 border-t border-sidebar-border p-1.5">
        <RailRow icon="server" label={t("nav.nodes")} count={allNodes().filter((node) => node.online).length} collapsed={!wide()} selected={activePanel() === "nodes"} onPress={() => togglePanel("nodes")} />
        <RailRow icon="sliders" label={t("dashboard.sources")} collapsed={!wide()} selected={activePanel() === "sources"} onPress={() => togglePanel("sources")} />
        <RailRow icon="cloud" label={t("dashboard.cloud")} collapsed={!wide()} selected={activePanel() === "cloud"} onPress={() => togglePanel("cloud")} />
        <RailRow icon="sliders" label={t("nav.settings")} collapsed={!wide()} selected={activePanel() === "settings"} onPress={() => togglePanel("settings")} />
        <If when={wide()} else={<View class="items-center gap-1">
          <Menu placement="right" trigger={<Button variant="ghost" size="sm" surface="sidebar" accessibilityLabel={t("locale.label")}><Icon name="command" tone="sidebar-foreground" /></Button>}>
            <Each of={localeSelectItems()} key={(item) => item.value}>{(item) => <MenuItem label={item().title}
              checked={getLocalePreference() === item().value} onSelect={() => {
                const value = item().value;
                if (value === "system" || value === "en" || value === "zh-CN") applyLocalePreference(value);
              }} />}</Each>
          </Menu>
          <Button variant="ghost" size="sm" surface="sidebar" accessibilityLabel="GitHub" onPress={() => void openUrl("https://github.com/junjiepro/lian")}><Icon name="arrow-up-right" tone="sidebar-foreground" /></Button>
        </View>}>
          <View class="gap-1 px-0.5">
            <Select items={localeSelectItems()} value={getLocalePreference()} accessibilityLabel={t("locale.label")} size="xs" surface="sidebar" class="min-w-0"
              onChange={(value) => { if (value === "system" || value === "en" || value === "zh-CN") applyLocalePreference(value); }} />
            <LinkButton label="GitHub" href="https://github.com/junjiepro/lian" size="xs" surface="sidebar" />
          </View>
        </If>
      </View>
    </View>
    <View class="flex-1 min-w-0 min-h-0">
      <UpdateBanner />
      <If when={allNodes().length > 1}><View class="flex-row flex-wrap items-center gap-1.5 border-b border-border px-4 py-1">
        <Button label={t("dashboard.all_nodes")} size="xs" variant="ghost" selected={getActiveNodeFilter() === "all"} onPress={() => setActiveNodeFilter("all")} />
        <Each of={allNodes()} key={(node) => node.node_id}>{(node) => <Button label={`@${node().hostname}`} size="xs" variant="ghost" selected={getActiveNodeFilter() === node().node_id} onPress={() => setActiveNodeFilter(node().node_id)} />}</Each>
      </View></If>
      <If when={isWebLocalMode() && localWebLocked()}><LocalWebUnlock /></If>
      <If when={!isConnected() && !localWebLocked()}><View class="flex-row items-center gap-2 border-b border-border px-4 py-2">
        <Icon name="server" size="sm" tone="muted-foreground" /><View class="flex-1 gap-1">
          <If when={isCloudMode() && getCloudStatus()?.last_error}><Text class="text-xs text-status-waiting">{t("cloud.sync_stale")}</Text></If>
          <Text class="text-xs text-muted-foreground">{getLastError() ?? (isCloudMode() ? t("dashboard.offline_cloud") : t("connection.unreachable", { host: getDaemonHost() }))}</Text>
        </View>
        <IconButton icon="refresh-cw" size="xs" accessibilityLabel={t("dashboard.refresh")} onPress={refreshAllSources} />
      </View></If>
      <View class="flex-1 min-h-0 min-w-0 flex-row">
        <View class="flex-1 min-w-0 min-h-0">
          <If when={view() === "explore"} else={<>
          <If when={compareOpen()} else={<Scroll class="flex-1" contentClass={wide() ? "px-4 pb-6" : "px-3 pb-3"}>
            <If when={view() === "space"}>
              <If when={activeSpace()} else={<EmptyState title={t("space.empty_title")} instruction={spacesError() ?? t("space.empty_instruction")}
                action={<Button label={t("nav.explore")} icon="compass" size="sm" onPress={() => showView("explore")} />} />}>
                {(space) => <View class="gap-2 mt-4 pb-3 border-b border-border" testID="space-header">
                  <View class="flex-row flex-wrap items-center gap-2"><Text role="header" class="text-lg font-semibold text-foreground flex-1">{space().manifest.name}</Text>
                    <CapabilityShield pending={space().pending_exec.length > 0} approved={space().exec_approved && space().manifest.permissions.exec.length > 0} />
                  </View>
                  <Text class="text-sm text-foreground-secondary">{space().manifest.tagline}</Text>
                  <View class="flex-row flex-wrap gap-2">
                    <If when={space().pending_exec.length > 0}><Button label={t("space.approve_exec")} icon="shield" size="sm" variant="outline" onPress={() => void reviewSpacePermissions(space())} /></If>
                    <Button label={t("explore.ai_remix")} icon="sparkles" size="sm" variant="ghost" onPress={() => aiSpace.set(space())} />
                  </View>
                  <If when={space().last_error}><Text role="alert" class="text-xs text-status-failed">{space().last_error}</Text></If>
                </View>}
              </If>
            </If>
            <If when={showLive()}><View class="gap-2 mt-4"><Text role="header" class="text-base font-semibold text-foreground">{t("space.live_telemetry")}</Text>
              <Each of={taskOrder()}>{(id) => <TaskAtLevel id={id()} level="detail" space={activeSpace() ?? undefined} focused={focusedTaskId() === id()} />}</Each>
            </View></If>
            <If when={view() === "inbox" || (view() === "space" && activeSpace())}>
              <View class={`flex-row items-center justify-between ${wide() ? "mt-4 mb-2.5" : "mt-2 mb-1"}`}>
                <Text role="header" class={`${wide() ? "text-base" : "text-sm"} font-semibold text-foreground`}>{t("lightbox.blocking_decisions")}</Text>
                <If when={visibleWaiting() > 0}><Text class="text-xs text-status-waiting">{t("status.waiting_count", { count: visibleWaiting() })}</Text></If>
              </View>
              <If when={decisions().length > 0} else={<Text class="text-sm text-muted-foreground">{t("lightbox.no_decisions")}</Text>}>
                <View class={wide() ? "gap-2.5" : "gap-1.5"}><Each of={decisions()}>{(id) => <If when={getTaskSignal(id())?.()}>{(task) =>
                  <CanvasCard focused={focusedTaskId() === id()} class="gap-1">
                    <If when={(isCloudMode() || allNodes().length > 1) && nodeHostname(task().node_id)}><Text class="text-xs text-muted-foreground">@{nodeHostname(task().node_id)}</Text></If>
                    <If when={isCloudMode()}><Text class="text-xs text-muted-foreground">{t("cloud.remote_terminal_focus")}</Text></If>
                    <DecisionCard task={task()} compact={!wide()} focused={focusedTaskId() === id()} onFocusTerminal={focusTask} onInspect={openInspector} onMute={muteTask} onDismiss={dismissDecisionTask} />
                  </CanvasCard>
                }</If>}</Each></View>
              </If>
            </If>
            <If when={view() !== "board" && !decisionsOnly() && (view() !== "space" || activeSpace())}>
              <Text role="header" class={`${wide() ? "text-base mt-6 mb-2.5" : "text-sm mt-2.5 mb-1"} font-semibold text-foreground`}>{t("lightbox.delivered_today")}</Text>
              <If when={artifacts().length > 0} else={<EmptyState title={t("lightbox.empty_title")} instruction={t("lightbox.empty_instruction")} icon="layers" />}>
                <View class={`flex-row flex-wrap items-stretch ${wide() ? "gap-3" : "gap-2"}`}><Each of={artifacts()} key={(artifact) => artifact.id}>{(artifact) =>
                  <CanvasCard focused={focusedArtifactId() === artifact().id} class="min-w-0 flex-col" style={{ width: wide() ? "48%" : "100%", flexGrow: 1 }}>
                    <If when={isCloudMode()} else={<ArtifactCard artifact={artifact()} task={artifact().task} compact={!wide()} picked={pickedArtifactIds().includes(artifact().id)} focused={focusedArtifactId() === artifact().id}
                      onTogglePick={togglePickArtifact} onInspect={openInspector} onFocusTerminal={focusTask} />}>
                      <CloudArtifactCard artifact={artifact()} task={artifact().task} compact={!wide()} picked={pickedArtifactIds().includes(artifact().id)} focused={focusedArtifactId() === artifact().id}
                        onTogglePick={togglePickArtifact} onInspect={openInspector} onFocusTerminal={focusTask} />
                    </If>
                  </CanvasCard>
                }</Each></View>
              </If>
            </If>
            <If when={view() === "board" || genericIds().length > 0}>
              <View class={`flex-row flex-wrap items-center justify-between gap-2 ${wide() ? "mt-6 mb-2.5" : "mt-3 mb-1.5"}`}><Text role="header" class={`${wide() ? "text-base" : "text-sm"} font-semibold text-foreground`}>{t(view() === "space" ? "space.tasks" : "space.board_tasks")}</Text>
                <If when={view() !== "board"}><SegmentedControl accessibilityLabel="Task display level" value={level()} onChange={(value) => level.set(value as ViewLevel)} size="xs" items={[{ value: "badge", label: t("view.badge") }, { value: "compact", label: t("view.compact") }, { value: "detail", label: t("view.detail") }]} /></If>
              </View>
              <If when={view() === "board"} else={<View class="gap-2"><Each of={genericIds()}>{(id) => <TaskAtLevel id={id()} level={level()} focused={focusedTaskId() === id()} />}</Each></View>}>
                <If when={activeBoard()}>{(board) => <View class="gap-2">
                  <If when={board().description}><Text class="text-sm text-muted-foreground">{board().description}</Text></If>
                  <Each of={sortedWidgets()} key={(widget) => `${board().id}:${widget.id}`}>{(widget) => <WidgetSection boardId={board().id} widget={widget()} focusedId={focusedTaskId()} />}</Each>
                  <If when={sortedWidgets().length === 0}><Each of={boardIds()}>{(id) => <TaskAtLevel id={id()} level={level()} focused={focusedTaskId() === id()} />}</Each></If>
                </View>}</If>
              </If>
            </If>
          </Scroll>}>
            <ContactComparePanel onInspectTask={openInspector} />
          </If>
          <If when={pickedArtifactIds().length > 0}><CompareBar onInspectTask={openInspector} /></If>
          <DevelopingStrip taskIds={developing()} onSelectTask={openInspector} onFocusTask={focusTask} />
          </>}><ExploreView wide={wide()} onOpenSpace={switchSpace} /></If>
        </View>
        <If when={wide() && activePanel() !== "none"}><View class="w-80 shrink-0 border-l border-border bg-card"><PanelContent /></View></If>
      </View>
    </View>
    </View>
    <If when={!wide()}><Sheet open={activePanel() !== "none"} side="right" onOpenChange={({ open }) => { if (!open) closePanel(); }}
      accessibilityLabel="Workspace panel" popupClass="w-80 max-w-full p-0 gap-0" closeOnSwipe><PanelContent /></Sheet></If>
    <If when={paletteOpen()}><CommandPalette open onClose={() => paletteOpen.set(false)} onSelectBoard={switchBoard} onSelectSpace={switchSpace} onOpenExplore={() => showView("explore")} taskId={commandTaskId() ?? undefined} /></If>
    <If when={onboardingOpen() && isSmartSetupAvailable()}><OnboardingWizard /></If>
    <If when={aiSpace()}>{(space) => <AiRemixDialog spaceId={space().manifest.id} name={space().manifest.name} cloneFirst={space().builtin} onClose={() => aiSpace.set(null)} onOpenSpace={switchSpace} />}</If>
    <ToastHost />
  </View>;
}
