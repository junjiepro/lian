import {
  batch,
  computed,
  type NotificationPermission,
  Notifications,
  platform,
  signal,
  setColorScheme,
  type Signal,
  Storage,
  untracked,
} from "nsh";
import { t } from "nsh/i18n";
import { Buffer } from "buffer";
import fs from "fs/promises";
import os from "os";
import path from "path";
import process from "process";
import { Haptics, isAvailable as isMobileHost } from "nsh/mobile";
import {
  clearStoredCloudSession,
  CloudAuthExpiredError,
  type CloudAuthResult,
  deleteCloudTask,
  fetchCloudSnapshot,
  loadAlertsEnabled,
  loadCloudProjectConfig,
  loadStoredCloudSession,
  notifyWaitingInputTask,
  queueDurableCloudAction,
  refreshCloudSessionIfNeeded,
  registerCompanionDevice,
  saveAlertsEnabled,
  saveCloudProjectConfig,
  saveStoredCloudSession,
  type StoredCloudProjectConfig,
  type StoredCloudSession,
  supabaseAuthRequest,
  SupabaseRealtimeClient,
  supabaseSignOut,
  syncAppWaitingBadge,
  upsertCloudBoard,
} from "./cloud";
import { initLocale } from "./locale";
import { pushToast } from "../ui/Toast";
import type {
  ActionResult,
  AiRemixResponse,
  ContextCapsule,
  CreateReceiptRequest,
  ReceiptResult,
  ExploreSpaceEntry,
  HandoffResult,
  SpaceContextSnapshot,
  SpaceRecord,
  ActivePanel,
  ArtifactItem,
  ArchiveArtifactResult,
  BoardConfig,
  CloudStatus,
  NodeInfo,
  OnboardingApplyRequest,
  OnboardingApplyResult as LegacyOnboardingApplyResult,
  OnboardingStatus,
  PairInfo,
  PeerConfig,
  PluginInfo,
  PublishArtifactRequest,
  SourceConfig,
  TaskItem,
  TaskRawResponse,
  TaskSelector,
  TaskStatus,
  ViewLevel,
  WsServerFrame,
  WsTier,
} from "./types";
import { checkUpdatesOnStartup, setWebConfigVersion } from "./updater";
import { currentWebOrigin, discoverCloudWebConfig, resolveRuntimeWebConfig } from "./webConfig";

const DEFAULT_DAEMON_HOST = "127.0.0.1:47291";

export const isWebTarget = platform.os === "web";
export const isMobileTarget =
  platform.os === "ios" || platform.os === "android" || platform.idiom === "phone";
export const isCloudOnlyTarget = isWebTarget || isMobileTarget;

const appMode = signal<"local" | "cloud">(isCloudOnlyTarget ? "cloud" : "local");
const webModeDetecting = signal(isWebTarget);
const webLocalMode = signal(false);
const webModeUnknown = signal(false);
const discoveryOrigin = signal("");
let webBootGen = 0;
const webConfigPrepopulated = signal(false);
const webConfigOrigin = signal<string | null>(null);
const daemonHost = signal(DEFAULT_DAEMON_HOST);
const daemonSecure = signal(false);
const daemonWsEndpoint = signal<string | null>(null);
const daemonToken = signal<string | null>(null);
export const daemonHttpUrl = () => `${daemonSecure() ? "https" : "http"}://${daemonHost()}`;
export const localWebLocked = signal(false);
export const localWebUnlocking = signal(false);
export const localWebUnlockError = signal<string | null>(null);

function daemonFetch(path: string, init: RequestInit = {}): Promise<Response> {
  if (isCloudMode() || webModeUnknown()) return Promise.reject(new Error(t("cloud.local_only_feature")));
  const headers = new Headers(init.headers);
  const token = daemonToken();
  if (token && !headers.has("Authorization")) {
    headers.set("Authorization", `Bearer ${token}`);
  }
  return fetch(`${daemonHttpUrl()}${path}`, {
    ...init,
    credentials: "same-origin",
    headers,
  });
}

function setDaemonEndpoint(endpoint: string) {
  const url = new URL(endpoint);
  if (url.protocol !== "http:" && url.protocol !== "https:") {
    throw new Error("Daemon endpoint must use HTTP or HTTPS");
  }
  if (url.username || url.password || url.search || url.hash) {
    throw new Error("Daemon endpoint must not contain credentials, query or fragment");
  }
  const originChanged = url.origin !== new URL(daemonHttpUrl()).origin;
  const endpointChanged = `${url.protocol}//${url.host}${url.pathname.replace(/\/+$/, "")}` !== daemonHttpUrl();
  batch(() => {
    if (endpointChanged) { localWebLocked.set(false); localWebUnlocking.set(false); localWebUnlockError.set(null); }
    if (originChanged) {
      daemonToken.set(null);
      explicitDaemonToken = false;
      resetSpaceContext();
      daemonWsEndpoint.set(null);
    }
    daemonHost.set(`${url.host}${url.pathname.replace(/\/+$/, "")}`);
    daemonSecure.set(url.protocol === "https:");
  });
}

const connected = signal(false);
const lastError = signal<string | null>(null);
const node = signal<NodeInfo | null>(null);
const nodes = signal<NodeInfo[]>([]);
// Entity identity is stable; summary/telemetry writes never touch taskOrder or indexes.
export const taskSignals = new Map<string, Signal<TaskItem>>();
export const taskOrder = signal<string[]>([]);
export const tasks = computed<TaskItem[]>(() =>
  taskOrder().map((id) => taskSignals.get(id)!()),
);
export function getTaskSignal(id: string): Signal<TaskItem> | undefined {
  return taskSignals.get(id);
}

export const waitingCount = signal<number>(0);
export const runningCount = signal<number>(0);
export const artifactCount = signal<number>(0);
export const decisionCount = signal<number>(0);

const statusIndexes = new Map<TaskStatus, Set<string>>();
const statusRevisions = new Map<TaskStatus, Signal<number>>();
for (const status of ["running", "waiting_input", "idle", "succeeded", "failed", "unknown"] as const) {
  statusIndexes.set(status, new Set());
  statusRevisions.set(status, signal(0));
}
const childIdsByParent = new Map<string, string[]>();
const childrenRevision = signal(0);
export const childrenByParent = computed<Map<string, string[]>>(() => {
  childrenRevision();
  return new Map(childIdsByParent);
});

const decisionTaskIds = new Set<string>();
const decisionRevision = signal(0);
export const activeDecisionTaskIds = computed<string[]>(() => {
  decisionRevision();
  return [...decisionTaskIds];
});
const developingIds = new Set<string>();
const developingRevision = signal(0);
export const developingTaskIds = computed<string[]>(() => {
  developingRevision();
  return [...developingIds];
});

export type DeliveredArtifact = ArtifactItem & { readonly task: TaskItem };
const artifactsByTask = new Map<string, DeliveredArtifact[]>();
const artifactOwnerById = new Map<string, string>();
const artifactsRevision = signal(0);
export const deliveredArtifacts = computed<DeliveredArtifact[]>(() => {
  artifactsRevision();
  return [...artifactsByTask.values()].flat().sort((a, b) => b.created_at - a.created_at);
});
export const allSpaces = signal<SpaceRecord[]>([]);
export const activeSpaceId = signal<string | null>(null);
export const activeSpace = computed<SpaceRecord | null>(() =>
  allSpaces().find((space) => space.manifest.id === activeSpaceId()) ?? null,
);
export const exploreCatalog = signal<ExploreSpaceEntry[]>([]);
export const exploreLoading = signal(false);
export const capsulesByTask = signal<Record<string, ContextCapsule>>({});
let spacesRevision = 0;
let spacesRequest = 0;
let exploreRequest = 0;

/** Additive apply counts remain optional for older local daemons. */
export type OnboardingApplyResult = LegacyOnboardingApplyResult & {
  configured_count?: number;
  detected_count?: number;
};

export const onboardingStatus = signal<OnboardingStatus | null>(null);
export const onboardingOpen = signal(false);
export const onboardingLoading = signal(false);
export const onboardingApplying = signal(false);
export const onboardingError = signal<string | null>(null);
const ONBOARDING_DONE_KEY = "lian:onboarding_v2_done";
let onboardingRequest = 0;
let onboardingApplyRequest = 0;

/** Smart Setup is a local Desktop/Web workflow, never a terminal or cloud gate. */
export const isSmartSetupAvailable = () => !isCloudMode() && !isMobileTarget
  && platform.idiom !== "terminal" && !isWebModeDetecting();

function replaceSpaces(spaces: SpaceRecord[]) {
  batch(() => {
    spacesRevision += 1;
    allSpaces.set(spaces);
    if (activeSpaceId() && !spaces.some((space) => space.manifest.id === activeSpaceId())) activeSpaceId.set(null);
  });
}

function upsertSpace(space: SpaceRecord) {
  const current = allSpaces().find((item) => item.manifest.id === space.manifest.id);
  if (current && (current.updated_at > space.updated_at || JSON.stringify(current) === JSON.stringify(space))) return;
  spacesRevision += 1;
  allSpaces.update((list) => current
    ? list.map((item) => item.manifest.id === space.manifest.id ? space : item)
    : [...list, space]);
}

function rememberCapsule(capsule: ContextCapsule) {
  const previous = capsulesByTask()[capsule.origin_task_id];
  if (previous && previous.created_at > capsule.created_at) return;
  batch(() => {
    if (previous?.id !== capsule.id) capsulesByTask.update((list) => ({ ...list, [capsule.origin_task_id]: capsule }));
    const entity = getTaskSignal(capsule.origin_task_id);
    if (entity && entity().context_capsule_id !== capsule.id) entity.set({ ...entity(), context_capsule_id: capsule.id });
  });
}

function resetSpaceContext() {
  batch(() => {
    spacesRequest += 1;
    exploreRequest += 1;
    replaceSpaces([]);
    exploreCatalog.set([]);
    exploreLoading.set(false);
    capsulesByTask.set({});
    onboardingRequest += 1;
    onboardingApplyRequest += 1;
    onboardingStatus.set(null);
    onboardingOpen.set(false);
    onboardingLoading.set(false);
    onboardingApplying.set(false);
    onboardingError.set(null);
  });
}

export function selectSpace(id: string | null) { activeSpaceId.set(id); }

const boards = signal<BoardConfig[]>([]);
const sources = signal<SourceConfig[]>([]);
const plugins = signal<PluginInfo[]>([]);
const peers = signal<PeerConfig[]>([]);
const pairInfo = signal<PairInfo | null>(null);
const remoteBoardsNodeId = signal<string | null>(null);
const remoteBoards = signal<BoardConfig[]>([]);
const actionFeedback = signal<ActionResult | null>(null);

// M4 / M5: Supabase Cloud Sync + Mobile Companion + Web Config Discovery state
const cloudSession = signal<StoredCloudSession | null>(null);
const cloudStatus = signal<CloudStatus | null>(null);
const cloudProjectConfig = signal<StoredCloudProjectConfig>({
  supabaseUrl: "",
  anonKey: "",
  cloudWebUrl: "",
});
const cloudRestoring = signal(isMobileTarget);
const cloudAuthLoading = signal(false);
const cloudAuthError = signal<string | null>(null);
const cloudDiscoverLoading = signal(false);
const alertsEnabled = signal(true);
const notificationPermission = signal<NotificationPermission>("default");
export type AppearancePreference = "system" | "light" | "dark";
const appearancePreference = signal<AppearancePreference>("system");
let appearanceTouched = false;
let appearanceStorage = Promise.resolve();
export const getAppearancePreference = () => appearancePreference();
export function applyAppearancePreference(preference: AppearancePreference): void {
  appearanceTouched = true;
  appearancePreference.set(preference);
  setColorScheme(preference);
  appearanceStorage = appearanceStorage.then(() => Storage.setItem("lian:appearance", preference)).catch(() => {});
}

const activeBoardId = signal<string>("agents");
const activeNodeFilter = signal<string>("all");
export const selectedTaskId = signal<string | null>(null);
const selectedArtifactId = signal<string | null>(null);
export const activePanel = signal<ActivePanel>("none");
export const pickedArtifactIds = signal<string[]>([]);
export const compareOpen = signal<boolean>(false);
export const nowTick = signal<number>(Date.now());
export const clockActive = signal<boolean>(false);
export const currentWsTier = signal<WsTier>("compact");
let clockTimer: number | null = null;
const pendingRawRequests = new Map<string, Promise<TaskRawResponse>>();

// Multi-window visibility signals (Desktop surfaces)
const dashboardOpen = signal(true);
const hudOpen = signal(false);
const trayPopupOpen = signal(false);

let ws: WebSocket | null = null;
let rtClient: SupabaseRealtimeClient | null = null;
let reconnectTimer: number | null = null;
let cloudSyncTimer: number | null = null;
let feedbackTimer: number | null = null;
let started = false;
let explicitDaemonEndpoint = false;
let explicitDaemonToken = false;
let cloudBootSnapshotLoaded = false;
// Every auth lifecycle invalidates all outstanding refreshes, snapshots and relay results.
let cloudAuthGen = 0;
let cloudSessionStorage = Promise.resolve();
let pendingCloudSnapshot: { gen: number; promise: Promise<boolean> } | null = null;

/** Serialize writes so a sign-out clear always follows an already-started token write. */
function persistCloudSession(sess: StoredCloudSession | null, gen: number): Promise<void> {
  const write = cloudSessionStorage.then(async () => {
    if (gen !== cloudAuthGen) return;
    if (sess) await saveStoredCloudSession(sess);
    else await clearStoredCloudSession();
  });
  cloudSessionStorage = write.catch(() => {});
  return write;
}
const prevTaskStatusById = new Map<string, TaskStatus>();

const STATUS_RANK: Record<TaskStatus, number> = {
  waiting_input: 0,
  failed: 1,
  running: 2,
  idle: 3,
  succeeded: 4,
  unknown: 5,
};

function sortTasks(list: TaskItem[]): TaskItem[] {
  return [...list].sort((a, b) => {
    const r = (STATUS_RANK[a.status] ?? 9) - (STATUS_RANK[b.status] ?? 9);
    return r !== 0 ? r : b.updated_at - a.updated_at;
  });
}

function updateStatusIndex(status: TaskStatus, id: string, add: boolean) {
  const ids = statusIndexes.get(status)!;
  if (add ? ids.has(id) : !ids.has(id)) return;
  if (add) ids.add(id);
  else ids.delete(id);
  statusRevisions.get(status)!.update((n) => n + 1);
  const count = status === "waiting_input" ? waitingCount : status === "running" ? runningCount : null;
  count?.update((n) => n + (add ? 1 : -1));
}

function updateMembership(
  ids: Set<string>, revision: Signal<number>, id: string, before: boolean, after: boolean,
) {
  if (before === after) return;
  if (after) ids.add(id);
  else ids.delete(id);
  revision.update((n) => n + 1);
}

function prunePickedArtifacts() {
  const picked = pickedArtifactIds();
  const next = picked.filter((id) => artifactOwnerById.has(id));
  if (next.length !== picked.length) pickedArtifactIds.set(next);
  if (next.length < 2) compareOpen.set(false);
}

function updateArtifactIndex(id: string, previous?: TaskItem, next?: TaskItem) {
  const before = previous?.artifacts ?? [];
  const after = next?.artifacts ?? [];
  // Frames are parsed afresh: reference inequality alone is not an artifact change.
  if (before === after || JSON.stringify(before) === JSON.stringify(after)) return;
  const oldDelivered = artifactsByTask.get(id) ?? [];
  for (const artifact of oldDelivered) artifactOwnerById.delete(artifact.id);
  const entity = taskSignals.get(id);
  const delivered: DeliveredArtifact[] = after.filter((a) => !a.archived).map((artifact) => ({
    ...artifact,
    // Metadata stays live without making the gallery subscribe to every task's telemetry.
    get task() { return entity!(); },
  }));
  if (delivered.length > 0) artifactsByTask.set(id, delivered);
  else artifactsByTask.delete(id);
  for (const artifact of delivered) artifactOwnerById.set(artifact.id, id);
  const delta = delivered.length - oldDelivered.length;
  if (delta !== 0) artifactCount.update((n) => n + delta);
  artifactsRevision.update((n) => n + 1);
  prunePickedArtifacts();
}

function updateTaskIndexes(id: string, previous?: TaskItem, next?: TaskItem) {
  if (previous?.status !== next?.status) {
    if (previous) updateStatusIndex(previous.status, id, false);
    if (next) updateStatusIndex(next.status, id, true);
  }
  const oldParent = previous?.parent_id || null;
  const newParent = next?.parent_id || null;
  if (oldParent !== newParent) {
    if (oldParent) {
      const children = (childIdsByParent.get(oldParent) ?? []).filter((child) => child !== id);
      if (children.length > 0) childIdsByParent.set(oldParent, children);
      else childIdsByParent.delete(oldParent);
    }
    if (newParent) childIdsByParent.set(newParent, [...(childIdsByParent.get(newParent) ?? []), id]);
    childrenRevision.update((n) => n + 1);
  }
  const hadDecision = previous?.decision != null;
  const hasDecision = next?.decision != null;
  if (hadDecision !== hasDecision) decisionCount.update((n) => n + (hasDecision ? 1 : -1));
  updateMembership(decisionTaskIds, decisionRevision, id,
    hadDecision || previous?.status === "waiting_input",
    hasDecision || next?.status === "waiting_input");
  updateMembership(developingIds, developingRevision, id,
    previous?.status === "running" && !hadDecision,
    next?.status === "running" && !hasDecision);
  updateArtifactIndex(id, previous, next);
}

function upsertTask(task: TaskItem, updateOrder = true) {
  untracked(() => batch(() => {
    const entity = taskSignals.get(task.id);
    const previous = entity?.();
    if (previous && task.updated_at < previous.updated_at) return;
    const advanced = previous && task.updated_at > previous.updated_at;
    if (advanced) pendingRawRequests.delete(task.id);
    // Compact frames may reuse details only at the exact same task revision.
    const next = task.raw === undefined && !advanced && previous?.raw !== undefined
      ? { ...task, raw: previous.raw }
      : task;
    if (entity) entity.set(next);
    else taskSignals.set(task.id, signal(next));
    updateTaskIndexes(task.id, previous, next);
    if (!entity && updateOrder) {
      taskOrder.update((ids) => {
        const at = ids.findIndex((id) => {
          const other = taskSignals.get(id)!();
          return STATUS_RANK[next.status] < STATUS_RANK[other.status]
            || (next.status === other.status && next.updated_at > other.updated_at);
        });
        const order = [...ids];
        order.splice(at < 0 ? order.length : at, 0, task.id);
        return order;
      });
    }
  }));
}

function removeTask(id: string, updateOrder = true) {
  untracked(() => batch(() => {
    const previous = taskSignals.get(id)?.();
    if (!previous) return;
    taskSignals.delete(id);
    updateTaskIndexes(id, previous);
    if (updateOrder) taskOrder.update((ids) => ids.filter((taskId) => taskId !== id));
    prevTaskStatusById.delete(id);
    pendingRawRequests.delete(id);
    if (selectedTaskId() === id) closePanel();
  }));
}

function replaceTasks(list: TaskItem[]) {
  untracked(() => batch(() => {
    const incoming = new Map(list.map((task) => [task.id, task]));
    for (const id of taskSignals.keys()) {
      if (!incoming.has(id)) removeTask(id, false);
    }
    for (const task of incoming.values()) upsertTask(task, false);
    const order = sortTasks([...incoming.values()]).map((task) => task.id);
    const previous = taskOrder();
    if (order.length !== previous.length || order.some((id, i) => id !== previous[i])) {
      taskOrder.set(order);
    }
  }));
}

// Array slots read the current entity lazily. Reading only .length (legacy tray)
// subscribes to status membership, not to every task's summary/telemetry signal.
function taskList(ids: Iterable<string>): TaskItem[] {
  const list: TaskItem[] = [];
  for (const id of ids) {
    Object.defineProperty(list, list.length, {
      enumerable: true,
      configurable: true,
      get: () => taskSignals.get(id)!(),
    });
  }
  return list;
}

function tasksWithStatus(status: TaskStatus) {
  return computed<TaskItem[]>(() => {
    statusRevisions.get(status)!();
    return taskList(statusIndexes.get(status)!);
  });
}

function companionPlatform(): "ios" | "android" | "web" {
  if (platform.os === "ios") return "ios";
  if (platform.os === "android") return "android";
  return "web";
}

// Public read accessors
export const getAppMode = () => appMode();
export const isCloudMode = () => appMode() === "cloud";
export const isWebModeDetecting = () => webModeDetecting();
export const isWebModeUnknown = () => webModeUnknown();
export const webDiscoveryOrigin = () => discoveryOrigin();
export const isWebLocalMode = () => webLocalMode();
export const isWebConfigPrepopulated = () => webConfigPrepopulated();
export const getWebConfigOrigin = () => webConfigOrigin();
export const getDaemonHost = () => daemonHost();
export const getDaemonToken = () => daemonToken();
export function setDaemonToken(token: string | null) {
  explicitDaemonToken = true;
  const next = token?.trim() || null;
  if (daemonToken() !== next) resetSpaceContext();
  daemonToken.set(next);
}
export const isConnected = () => connected();
export const getLastError = () => lastError();
export const getNode = () => node();
export const allNodes = () => nodes();
export const allTasks = () => tasks();
export const allBoards = () => boards();
export const allSources = () => sources();
export const allPlugins = () => plugins();
export const allPeers = () => peers();
export const getPairInfo = () => pairInfo();
export const getRemoteBoardsNodeId = () => remoteBoardsNodeId();
export const getRemoteBoards = () => remoteBoards();
export const getActionFeedback = () => actionFeedback();

export const getCloudSession = () => cloudSession();
export const isCloudAuthenticated = () => Boolean(cloudSession());
export const getCloudStatus = () => cloudStatus();
export const getCloudProjectConfig = () => cloudProjectConfig();
export const isCloudRestoring = () => cloudRestoring();
export const isCloudAuthLoading = () => cloudAuthLoading();
export const isCloudDiscoverLoading = () => cloudDiscoverLoading();
export const getCloudAuthError = () => cloudAuthError();
export const isAlertsEnabled = () => alertsEnabled();
export const getNotificationPermission = () => notificationPermission();

export const getActiveBoardId = () => activeBoardId();
export const getActiveNodeFilter = () => activeNodeFilter();
export const getSelectedTaskId = () => selectedTaskId();
export const getSelectedArtifactId = () => selectedArtifactId();
export const isSourcesPanelOpen = () => activePanel() === "sources";
export const isNodesPanelOpen = () => activePanel() === "nodes";
export const isCloudPanelOpen = () => activePanel() === "cloud";
export const isDashboardOpen = () => dashboardOpen();
export const isHudOpen = () => hudOpen();
export const isTrayPopupOpen = () => trayPopupOpen();

export const activeBoard = computed<BoardConfig | null>(() => {
  const list = boards();
  if (list.length === 0) return null;
  return list.find((b) => b.id === activeBoardId()) ?? list[0];
});

export const selectedTask = computed<TaskItem | null>(() => {
  const id = selectedTaskId();
  if (!id) return null;
  taskOrder(); // Rebind if a selected ID first arrives in a later snapshot.
  return taskSignals.get(id)?.() ?? null;
});

/** The clicked proof stays selected even when its siblings are reordered. */
export const selectedArtifact = computed<ArtifactItem | null>(() => {
  const id = selectedArtifactId();
  return id ? selectedTask()?.artifacts?.find((artifact) => artifact.id === id && !artifact.archived) ?? null : null;
});

export const waitingTasks = tasksWithStatus("waiting_input");
export const runningTasks = tasksWithStatus("running");
export const failedTasks = tasksWithStatus("failed");

export function nodeHostname(nodeId: string): string | null {
  const found = nodes().find((n) => n.node_id === nodeId);
  return found ? found.hostname : null;
}

export function isRemoteTask(task: TaskItem): boolean {
  if (appMode() === "cloud") return Boolean(task.node_id);
  const local = node();
  return Boolean(local && task.node_id && task.node_id !== local.node_id);
}

export function childTasksOf(parentId: string): TaskItem[] {
  return (childrenByParent().get(parentId) ?? []).map((id) => taskSignals.get(id)!());
}

export function selectorMatches(sel: TaskSelector, task: TaskItem): boolean {
  const nodeFilter = activeNodeFilter();
  if (nodeFilter !== "all" && task.node_id !== nodeFilter) {
    return false;
  }
  if (
    sel.node_ids.length > 0 &&
    !sel.node_ids.some((n) => n === "*" || n === task.node_id)
  ) {
    return false;
  }
  if (
    sel.source_ids.length > 0 &&
    !sel.source_ids.some(
      (s) => s === "*" || s === task.source_id || task.source_id.startsWith(s),
    )
  ) {
    return false;
  }
  if (
    sel.kinds.length > 0 &&
    !sel.kinds.some((k) => k === "*" || k === task.kind)
  ) {
    return false;
  }
  if (sel.statuses.length > 0 && !sel.statuses.includes(task.status)) {
    return false;
  }
  if (
    sel.tags.length > 0 &&
    !sel.tags.every((tag) => task.tags.includes(tag))
  ) {
    return false;
  }
  return true;
}

/** Explicit membership or any declared selector/observe source; empty selectors match nothing. */
export function spaceMatchesTask(space: SpaceRecord, task: TaskItem): boolean {
  if (task.space_id === space.manifest.id) return true;
  const sourceMatches = (id: string) => id === "*" || id === task.source_id
    || task.source_id.startsWith(`${id}.`) || task.source_id.startsWith(`${id}:`);
  return space.manifest.permissions.observe.some(sourceMatches)
    || space.manifest.sources.some((source) => source.kind === "selector" && (
      source.source_ids.some(sourceMatches)
      || source.kinds.some((kind) => kind === "*" || kind === task.kind)
      || source.tags.some((tag) => tag === "*" || task.tags.includes(tag))
    ));
}

export function tasksForSelector(sel: TaskSelector): TaskItem[] {
  const matched = tasks().filter((t) => selectorMatches(sel, t));
  const matchedIds = new Set(matched.map((t) => t.id));
  return matched.filter((t) => !t.parent_id || !matchedIds.has(t.parent_id));
}

function showFeedback(res: ActionResult) {
  actionFeedback.set(res);
  if (feedbackTimer !== null) clearTimeout(feedbackTimer);
  feedbackTimer = setTimeout(() => {
    actionFeedback.set(null);
    feedbackTimer = null;
  }, 4000);
}

function maybeAlertWaitingTask(task: TaskItem) {
  const prev = prevTaskStatusById.get(task.id);
  prevTaskStatusById.set(task.id, task.status);

  if (!cloudBootSnapshotLoaded || !alertsEnabled()) return;
  if (task.status === "waiting_input" && prev !== "waiting_input") {
    void notifyWaitingInputTask(task, nodeHostname(task.node_id));
    if (isMobileHost) {
      try {
        Haptics.notification("warning");
      } catch {
        // ignore if haptics unsupported
      }
    }
  }
}

function updateWaitingBadge() {
  if (appMode() !== "cloud") return;
  void syncAppWaitingBadge(waitingCount());
}

// UI state mutations
export function selectBoard(id: string) {
  activeBoardId.set(id);
}

export function setActiveNodeFilter(nodeId: string) {
  activeNodeFilter.set(nodeId);
}

export function openPanel(panel: ActivePanel) {
  batch(() => {
    if (panel !== "inspector") {
      selectedTaskId.set(null);
      selectedArtifactId.set(null);
    }
    activePanel.set(panel);
  });
  if (panel === "nodes" && appMode() === "local") void fetchPairInfo();
}

export function closePanel() {
  openPanel("none");
}

export function togglePanel(panel: ActivePanel) {
  if (activePanel() === panel) closePanel();
  else openPanel(panel);
}

export function openInspector(taskId: string, artifactId?: string | null) {
  batch(() => {
    selectedTaskId.set(taskId);
    selectedArtifactId.set(artifactId ?? null);
    activePanel.set("inspector");
  });
}

export function selectTask(id: string | null) {
  if (id !== null) openInspector(id);
  else if (activePanel() === "inspector") closePanel();
  else batch(() => { selectedTaskId.set(null); selectedArtifactId.set(null); });
}

export function setSourcesPanelOpen(open: boolean) {
  if (open) openPanel("sources");
  else if (activePanel() === "sources") closePanel();
}

export function setNodesPanelOpen(open: boolean) {
  if (open) openPanel("nodes");
  else if (activePanel() === "nodes") closePanel();
}

export function setCloudPanelOpen(open: boolean) {
  if (open) openPanel("cloud");
  else if (activePanel() === "cloud") closePanel();
}

export function togglePickArtifact(id: string) {
  if (!artifactOwnerById.has(id)) return;
  batch(() => {
    pickedArtifactIds.update((ids) => ids.includes(id)
      ? ids.filter((picked) => picked !== id)
      : ids.length < 3 ? [...ids, id] : ids);
    if (pickedArtifactIds().length < 2) compareOpen.set(false);
  });
}

export function clearPickedArtifacts() {
  batch(() => {
    if (pickedArtifactIds().length > 0) pickedArtifactIds.set([]);
    compareOpen.set(false);
  });
}

export function isArtifactPicked(id: string): boolean {
  return pickedArtifactIds().includes(id);
}

export function setClockActive(active: boolean) {
  if (clockActive() === active) return;
  clockActive.set(active);
  if (clockTimer !== null) {
    clearInterval(clockTimer);
    clockTimer = null;
  }
  if (active) {
    nowTick.set(Date.now());
    clockTimer = setInterval(() => nowTick.set(Date.now()), 10_000);
  }
}

export function setDashboardOpen(open: boolean) {
  dashboardOpen.set(open);
}

export function setHudOpen(open: boolean) {
  hudOpen.set(open);
}

export function toggleHud() {
  hudOpen.update((v) => !v);
}

export function setTrayPopupOpen(open: boolean) {
  trayPopupOpen.set(open);
}

export function setAppMode(mode: "local" | "cloud") {
  if (appMode() === mode) return;
  cloudAuthGen += 1;
  resetSpaceContext();
  appMode.set(mode);
  localWebLocked.set(false); localWebUnlocking.set(false); localWebUnlockError.set(null);
  if (mode === "cloud") {
    stopLocalWs();
    cloudRestoring.set(false);
  } else {
    stopCloudConnection();
    connectDaemon();
  }
}

// ============================================================================
// Local-first WebSocket transport to `liand` (Desktop / TUI)
// ============================================================================

function sendWs(payload: { type: string; [key: string]: unknown }) {
  try {
    if (ws && ws.readyState === WebSocket.OPEN) {
      ws.send(JSON.stringify(payload));
      return;
    }
  } catch { /* A closing socket must not silently discard a user's command. */ }
  if (payload.type !== "subscribe") {
    const message = t("connection.mutation_offline");
    pushToast({ message, kind: "error" });
    showFeedback({ ok: false, task_id: typeof payload.task_id === "string" ? payload.task_id : "",
      action_id: typeof payload.action_id === "string" ? payload.action_id : payload.type, message, toast_shown: true });
  }
}

export function setWsTier(tier: WsTier) {
  if (currentWsTier() === tier) return;
  currentWsTier.set(tier);
  sendWs({ type: "subscribe", tier });
}

function stopLocalWs() {
  if (reconnectTimer !== null) {
    clearTimeout(reconnectTimer);
    reconnectTimer = null;
  }
  if (ws) {
    try {
      ws.close();
    } catch {
      // ignore
    }
    ws = null;
  }
}

function handleFrame(frame: WsServerFrame) {
  switch (frame.type) {
    case "snapshot":
      batch(() => {
        node.set(frame.node);
        nodes.set(frame.nodes ?? [frame.node]);
        replaceTasks(frame.tasks);
        boards.set(frame.boards);
        sources.set(frame.sources);
        replaceSpaces(frame.spaces ?? []);
        if (frame.plugins) plugins.set(frame.plugins);
        if (frame.peers) peers.set(frame.peers);
        if (frame.cloud) cloudStatus.set(frame.cloud);
        if (
          frame.boards.length > 0 &&
          !frame.boards.some((b) => b.id === activeBoardId())
        ) {
          activeBoardId.set(frame.boards[0].id);
        }
      });
      break;
    case "task_upsert":
      upsertTask(frame.task);
      break;
    case "task_remove":
      removeTask(frame.id);
      break;
    case "board_updated":
      boards.update((list) => {
        const idx = list.findIndex((b) => b.id === frame.board.id);
        if (idx >= 0) {
          const copy = [...list];
          copy[idx] = frame.board;
          return copy;
        }
        return [...list, frame.board];
      });
      break;
    case "space_updated":
      upsertSpace(frame.space);
      break;
    case "space_removed":
      replaceSpaces(allSpaces().filter((space) => space.manifest.id !== frame.id));
      break;
    case "capsule_created":
      rememberCapsule(frame.capsule);
      break;
    case "source_updated":
      sources.update((list) => {
        const idx = list.findIndex((s) => s.id === frame.source.id);
        if (idx >= 0) {
          const copy = [...list];
          copy[idx] = frame.source;
          return copy;
        }
        return [...list, frame.source];
      });
      break;
    case "plugins_updated":
      plugins.set(frame.plugins);
      break;
    case "nodes_updated":
      batch(() => {
        nodes.set(frame.nodes);
        peers.set(frame.peers);
      });
      break;
    case "cloud_updated":
      cloudStatus.set(frame.cloud);
      break;
    case "action_result":
      showFeedback(frame.result);
      break;
    case "pong":
      break;
  }
}

function scheduleReconnect() {
  if (reconnectTimer !== null || appMode() !== "local") return;
  reconnectTimer = setTimeout(() => {
    reconnectTimer = null;
    if (appMode() !== "local") return;
    if (!isCloudOnlyTarget && !explicitDaemonEndpoint) {
      void loadLocalDaemonInfoFromDisk().finally(() => {
        if (appMode() === "local" && !ws) connectDaemon();
      });
    } else {
      connectDaemon();
    }
  }, 2000);
}

export function connectDaemon() {
  stopLocalWs();
  connected.set(false);

  if (appMode() !== "local" || webModeUnknown() || (isWebLocalMode() && localWebLocked())) return;
  const endpoint = new URL(daemonWsEndpoint() ?? `${daemonSecure() ? "wss" : "ws"}://${daemonHost()}/v1/ws`);
  const token = daemonToken();
  endpoint.searchParams.set("tier", currentWsTier());
  if (token) endpoint.searchParams.set("token", token);
  const url = endpoint.toString();
  try {
    const socket = new WebSocket(url);
    ws = socket;

    socket.onopen = () => {
      if (ws !== socket) return;
      sendWs({ type: "subscribe", tier: currentWsTier() });
      batch(() => {
        connected.set(true);
        lastError.set(null);
      });
    };

    socket.onmessage = (ev) => {
      if (ws !== socket || typeof ev.data !== "string") return;
      try {
        const frame = JSON.parse(ev.data) as WsServerFrame;
        handleFrame(frame);
      } catch {
        // ignore malformed frame
      }
    };

    socket.onerror = () => {
      if (ws !== socket) return;
      lastError.set(`Waiting for liand at ${daemonHost()}`);
    };

    socket.onclose = () => {
      if (ws !== socket) return;
      connected.set(false);
      ws = null;
      scheduleReconnect();
    };
  } catch (e) {
    connected.set(false);
    lastError.set(String(e));
    scheduleReconnect();
  }
}

// ============================================================================
// M4: Supabase Cloud Mode (Mandatory-Login Web & Mobile Companion)
// ============================================================================

function buildCloudStatusFromSession(
  sess: StoredCloudSession,
  rtConnected: boolean,
  nodeCount: number,
  lastSyncAt: number | null,
  err: string | null,
): CloudStatus {
  return {
    enabled: true,
    authenticated: true,
    realtime_connected: rtConnected,
    supabase_url: sess.supabaseUrl,
    user_id: sess.userId,
    email: sess.email,
    last_sync_at: lastSyncAt,
    last_error: err,
    cloud_node_count: nodeCount,
    include_raw: false,
  };
}

function stopCloudConnection() {
  if (cloudSyncTimer !== null) {
    clearInterval(cloudSyncTimer);
    cloudSyncTimer = null;
  }
  if (rtClient) {
    rtClient.close();
    rtClient = null;
  }
  cloudBootSnapshotLoaded = false;
  prevTaskStatusById.clear();
}

function handleCloudFailure(error: unknown, gen: number) {
  if (gen !== cloudAuthGen || !isCloudMode()) return;
  const msg = error instanceof CloudAuthExpiredError ? t("cloud.session_expired")
    : error instanceof Error ? error.message : String(error);
  if (error instanceof CloudAuthExpiredError) {
    const nextGen = ++cloudAuthGen;
    stopCloudConnection();
    batch(() => {
      cloudSession.set(null);
      cloudAuthError.set(msg);
      cloudAuthLoading.set(false);
      cloudRestoring.set(false);
      closePanel();
      clearPickedArtifacts();
    });
    void persistCloudSession(null, nextGen);
    void syncAppWaitingBadge(0);
  }
  batch(() => {
    connected.set(false);
    lastError.set(msg);
    const previous = cloudStatus();
    if (previous) cloudStatus.set({ ...previous, last_error: msg,
      authenticated: !(error instanceof CloudAuthExpiredError),
      realtime_connected: error instanceof CloudAuthExpiredError ? false : previous.realtime_connected });
  });
}

/** One in-flight reconcile per auth lifecycle: refresh grants cannot race each other. */
function applyCloudSnapshot(sess: StoredCloudSession, gen = cloudAuthGen): Promise<boolean> {
  if (gen !== cloudAuthGen || !isCloudMode()) return Promise.resolve(false);
  if (pendingCloudSnapshot?.gen === gen) return pendingCloudSnapshot.promise;
  const promise = performCloudSnapshot(sess, gen).finally(() => {
    if (pendingCloudSnapshot?.promise === promise) pendingCloudSnapshot = null;
  });
  pendingCloudSnapshot = { gen, promise };
  return promise;
}

async function performCloudSnapshot(sess: StoredCloudSession, gen: number): Promise<boolean> {
  try {
    const fresh = await refreshCloudSessionIfNeeded(sess);
    if (gen !== cloudAuthGen || !isCloudMode()) return false;
    if (fresh.accessToken !== sess.accessToken) {
      await persistCloudSession(fresh, gen);
      if (gen !== cloudAuthGen || !isCloudMode()) return false;
      cloudSession.set(fresh);
      rtClient?.updateSession(fresh);
    }
    const snap = await fetchCloudSnapshot(fresh);
    if (gen !== cloudAuthGen || !isCloudMode()) return false;
    batch(() => {
      connected.set(true);
      lastError.set(null);
      nodes.set(snap.nodes);
      boards.set(snap.boards);
      replaceTasks(snap.tasks);
      if (snap.boards.length > 0 && !snap.boards.some((b) => b.id === activeBoardId())) {
        activeBoardId.set(snap.boards[0].id);
      }
      cloudStatus.set(buildCloudStatusFromSession(fresh, cloudStatus()?.realtime_connected ?? false,
        snap.nodes.length, Date.now(), null));
    });
    if (!cloudBootSnapshotLoaded) {
      for (const task of snap.tasks) prevTaskStatusById.set(task.id, task.status);
      cloudBootSnapshotLoaded = true;
    } else {
      for (const task of snap.tasks) maybeAlertWaitingTask(task);
    }
    updateWaitingBadge();
    return true;
  } catch (error) {
    if (gen !== cloudAuthGen) return false;
    handleCloudFailure(error, gen);
    return false;
  }
}

function startCloudConnection(sess: StoredCloudSession, gen: number) {
  if (gen !== cloudAuthGen || !isCloudMode()) return;
  stopCloudConnection();
  batch(() => {
    // Do not show another account's retained cache while its first snapshot loads.
    nodes.set([]);
    boards.set([]);
    replaceTasks([]);
    connected.set(false);
    lastError.set(null);
    cloudSession.set(sess);
    cloudStatus.set(buildCloudStatusFromSession(sess, false, 0, null, null));
  });
  void applyCloudSnapshot(sess, gen);
  void registerCompanionDevice(sess, companionPlatform(), alertsEnabled());

  const isCurrent = () => gen === cloudAuthGen && isCloudMode() && cloudSession() !== null;
  rtClient = new SupabaseRealtimeClient(sess, {
    onConnected: (isLive) => {
      if (!isCurrent()) return;
      const cur = cloudSession()!;
      const prev = cloudStatus();
      cloudStatus.set(buildCloudStatusFromSession(cur, isLive, nodes().length,
        prev?.last_sync_at ?? null, prev?.last_error ?? null));
    },
    onTaskUpsert: (task) => {
      if (!isCurrent()) return;
      maybeAlertWaitingTask(task);
      upsertTask(task);
      updateWaitingBadge();
    },
    onTaskRemove: (id) => {
      if (!isCurrent()) return;
      removeTask(id);
      updateWaitingBadge();
    },
    onBoardUpdated: (board) => {
      if (!isCurrent()) return;
      boards.update((list) => list.some((b) => b.id === board.id)
        ? list.map((b) => b.id === board.id ? board : b) : [...list, board]);
    },
    onActionResult: (res) => {
      if (isCurrent()) showFeedback(res);
    },
  });
  rtClient.connect();
  cloudSyncTimer = setInterval(() => {
    const cur = cloudSession();
    if (isCurrent() && cur) void applyCloudSnapshot(cur, gen);
  }, 15_000);
}

async function restoreCloudSession() {
  const gen = cloudAuthGen;
  cloudRestoring.set(true);
  try {
    const saved = await loadStoredCloudSession();
    if (gen !== cloudAuthGen || !isCloudMode()) return;
    if (saved) startCloudConnection(saved, gen);
  } catch (error) {
    if (gen === cloudAuthGen) handleCloudFailure(error, gen);
  } finally {
    if (gen === cloudAuthGen) cloudRestoring.set(false);
  }
}

export async function discoverCloudProject(webUrl: string): Promise<{
  cloudWebUrl: string;
  supabaseUrl: string;
  supabaseAnonKey: string;
} | null> {
  cloudDiscoverLoading.set(true);
  cloudAuthError.set(null);
  try {
    const discovered = await discoverCloudWebConfig(webUrl);
    const nextCfg: StoredCloudProjectConfig = {
      supabaseUrl: discovered.supabaseUrl,
      anonKey: discovered.supabaseAnonKey,
      cloudWebUrl: discovered.cloudWebUrl,
    };
    cloudProjectConfig.set(nextCfg);
    webConfigPrepopulated.set(true);
    webConfigOrigin.set(discovered.cloudWebUrl);
    await saveCloudProjectConfig(nextCfg);
    return discovered;
  } catch (e) {
    cloudAuthError.set(e instanceof Error ? e.message : String(e));
    return null;
  } finally {
    cloudDiscoverLoading.set(false);
  }
}

export async function cloudAuthSubmit(
  mode: "login" | "signup",
  email: string,
  password: string,
  supabaseUrl: string,
  anonKey: string,
  cloudWebUrl?: string,
): Promise<CloudAuthResult | null> {
  const gen = ++cloudAuthGen;
  cloudAuthLoading.set(true);
  cloudAuthError.set(null);
  try {
    let resolvedUrl = supabaseUrl.trim();
    let resolvedKey = anonKey.trim();
    let resolvedWebUrl = cloudWebUrl?.trim() || "";

    if ((!resolvedUrl || !resolvedKey) && resolvedWebUrl) {
      const discovered = await discoverCloudWebConfig(resolvedWebUrl);
      if (gen !== cloudAuthGen) return null;
      resolvedUrl = discovered.supabaseUrl;
      resolvedKey = discovered.supabaseAnonKey;
      resolvedWebUrl = discovered.cloudWebUrl;
    }

    const result = await supabaseAuthRequest(mode, email, password, resolvedUrl, resolvedKey, resolvedWebUrl || undefined);
    if (gen !== cloudAuthGen) return null;
    const cfg = { supabaseUrl: resolvedUrl, anonKey: resolvedKey, cloudWebUrl: resolvedWebUrl };
    await saveCloudProjectConfig(cfg);
    if (gen !== cloudAuthGen) return null;
    cloudProjectConfig.set(cfg);
    if (result.kind === "confirm_email") return result;
    await persistCloudSession(result.session, gen);
    if (gen !== cloudAuthGen) return null;
    startCloudConnection(result.session, gen);
    return result;
  } catch (e) {
    if (gen !== cloudAuthGen) return null;
    cloudAuthError.set(e instanceof Error ? e.message : String(e));
    return null;
  } finally {
    if (gen === cloudAuthGen) cloudAuthLoading.set(false);
  }
}

export function clearCloudAuthError() { cloudAuthError.set(null); }

export async function cloudSignOut(): Promise<void> {
  const gen = ++cloudAuthGen;
  const sess = cloudSession();
  stopCloudConnection();
  // The auth gate changes before network/storage awaits. Old completions have no owner.
  batch(() => {
    cloudSession.set(null);
    cloudStatus.set(null);
    cloudAuthError.set(null);
    cloudAuthLoading.set(false);
    cloudRestoring.set(false);
    resetSpaceContext();
    connected.set(false);
    nodes.set([]);
    replaceTasks([]);
    boards.set([]);
    closePanel();
    clearPickedArtifacts();
    activeNodeFilter.set("all");
    lastError.set(null);
    actionFeedback.set(null);
  });
  void syncAppWaitingBadge(0);
  void Notifications.closeAll().catch(() => {});
  await Promise.all([persistCloudSession(null, gen), supabaseSignOut(sess)]);
  if (gen !== cloudAuthGen) return;
}

export async function syncCloudNow(): Promise<void> {
  const gen = cloudAuthGen;
  const sess = cloudSession();
  if (!sess) return;
  const ok = await applyCloudSnapshot(sess, gen);
  if (gen !== cloudAuthGen) return;
  showFeedback({ ok, task_id: "cloud", action_id: "sync",
    message: ok ? `Synced ${nodes().length} nodes & ${tasks().length} tasks`
      : getLastError() ?? t("cloud.sync_stale") });
}

// ============================================================================
// Desktop `liand` Cloud Sync controls (optional cloud bridge for local daemon)
// ============================================================================

export async function daemonCloudAuth(
  mode: "login" | "signup",
  email: string,
  password: string,
  supabaseUrl: string,
  anonKey: string,
  cloudWebUrl?: string,
): Promise<boolean> {
  cloudAuthLoading.set(true);
  cloudAuthError.set(null);
  const url = supabaseUrl.trim().replace(/\/+$/, "");
  const key = anonKey.trim();
  const webUrl = cloudWebUrl?.trim().replace(/\/+$/, "") || "";
  try {
    await saveCloudProjectConfig({
      supabaseUrl: url,
      anonKey: key,
      cloudWebUrl: webUrl || undefined,
    });
    cloudProjectConfig.set({
      supabaseUrl: url,
      anonKey: key,
      cloudWebUrl: webUrl || undefined,
    });

    const path = mode === "signup" ? "/v1/cloud/signup" : "/v1/cloud/login";
    const resp = await daemonFetch(path, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        email: email.trim(),
        password,
        web_url: webUrl || null,
        supabase_url: url || null,
        anon_key: key || null,
      }),
    });
    const body = (await resp.json().catch(() => ({}))) as Record<string, unknown>;
    if (!resp.ok) {
      const msg =
        typeof body.error === "string" ? body.error : `Cloud auth failed (HTTP ${resp.status})`;
      cloudAuthError.set(msg);
      return false;
    }
    cloudStatus.set(body as unknown as CloudStatus);
    showFeedback({
      ok: true,
      task_id: "cloud",
      action_id: mode,
      message: `Connected liand to Supabase Cloud (${email.trim()})`,
    });
    return true;
  } catch (e) {
    cloudAuthError.set(e instanceof Error ? e.message : String(e));
    return false;
  } finally {
    cloudAuthLoading.set(false);
  }
}

export async function daemonCloudLogout(): Promise<void> {
  try {
    const resp = await daemonFetch("/v1/cloud/logout", {
      method: "POST",
    });
    if (resp.ok) {
      cloudStatus.set((await resp.json()) as CloudStatus);
    }
    showFeedback({
      ok: true,
      task_id: "cloud",
      action_id: "logout",
      message: "Signed out of Lian Cloud",
    });
  } catch (e) {
    showFeedback({
      ok: false,
      task_id: "cloud",
      action_id: "logout",
      message: e instanceof Error ? e.message : String(e),
    });
  }
}

export async function daemonCloudSync(): Promise<void> {
  try {
    const resp = await daemonFetch("/v1/cloud/sync", {
      method: "POST",
    });
    const body = (await resp.json().catch(() => ({}))) as Record<string, unknown>;
    if (!resp.ok) {
      showFeedback({
        ok: false,
        task_id: "cloud",
        action_id: "sync",
        message: typeof body.error === "string" ? body.error : "Cloud sync failed",
      });
      return;
    }
    cloudStatus.set(body as unknown as CloudStatus);
    showFeedback({
      ok: true,
      task_id: "cloud",
      action_id: "sync",
      message: "Supabase Cloud Control Plane synced",
    });
  } catch (e) {
    showFeedback({
      ok: false,
      task_id: "cloud",
      action_id: "sync",
      message: e instanceof Error ? e.message : String(e),
    });
  }
}

// ============================================================================
// M4.3: Notifications & Push Alert Preferences (Mobile / Web)
// ============================================================================

export async function requestWaitingAlertsPermission(): Promise<NotificationPermission> {
  try {
    const perm = await Notifications.requestPermission();
    notificationPermission.set(perm);
    const granted = perm === "granted";
    alertsEnabled.set(granted);
    await saveAlertsEnabled(granted);
    const sess = cloudSession();
    if (sess) {
      await registerCompanionDevice(sess, companionPlatform(), granted);
    }
    showFeedback({
      ok: granted,
      task_id: "alerts",
      action_id: "notify",
      message: granted
        ? "Waiting-input notifications enabled"
        : `Notification permission: ${perm}`,
    });
    return perm;
  } catch {
    notificationPermission.set("unavailable");
    return "unavailable";
  }
}

export async function setWaitingAlertsEnabled(enabled: boolean): Promise<void> {
  if (enabled && notificationPermission() === "default") {
    await requestWaitingAlertsPermission();
    return;
  }
  alertsEnabled.set(enabled);
  await saveAlertsEnabled(enabled);
  const sess = cloudSession();
  if (sess) {
    await registerCompanionDevice(sess, companionPlatform(), enabled);
  }
}

async function initBootstrapPrefs() {
  const [cfg, alerts, appearance] = await Promise.all([
    loadCloudProjectConfig(),
    loadAlertsEnabled(),
    Storage.getItem("lian:appearance").catch(() => null),
  ]);
  if (!appearanceTouched && (appearance === "system" || appearance === "light" || appearance === "dark")) {
    appearancePreference.set(appearance);
    setColorScheme(appearance);
  }
  const existing = cloudProjectConfig();
  cloudProjectConfig.set({
    supabaseUrl: existing.supabaseUrl || cfg.supabaseUrl,
    anonKey: existing.anonKey || cfg.anonKey,
    cloudWebUrl: existing.cloudWebUrl || cfg.cloudWebUrl,
  });
  alertsEnabled.set(alerts);

  try {
    const perm = await Notifications.permission();
    notificationPermission.set(perm);
  } catch {
    notificationPermission.set("unavailable");
  }

  try {
    Notifications.on("press", (ev) => {
      if (ev.id.startsWith("waiting:")) {
        const taskId = ev.id.slice("waiting:".length);
        if (taskId) {
          selectTask(taskId);
          setDashboardOpen(true);
        }
      }
    });
  } catch {
    // Notifications capability may be unavailable in TUI/headless
  }
}

async function bootWebRuntime() {
  const request = ++webBootGen;
  const authGen = ++cloudAuthGen;
  stopLocalWs();
  stopCloudConnection();
  batch(() => { localWebLocked.set(false); localWebUnlocking.set(false); localWebUnlockError.set(null); });
  webModeDetecting.set(true);
  const isCurrent = () => request === webBootGen && authGen === cloudAuthGen;
  try {
    const resolved = await resolveRuntimeWebConfig();
    if (!isCurrent()) return;
    await initLocale(resolved.defaultLocale);
    if (!isCurrent()) return;
    setWebConfigVersion(resolved.appVersion);
    discoveryOrigin.set(resolved.discoveryOrigin ?? resolved.cloudWebUrl ?? currentWebOrigin());
    if (resolved.mode === "unknown") {
      batch(() => {
        webModeUnknown.set(true);
        webLocalMode.set(false);
        connected.set(false);
        cloudRestoring.set(false);
        webModeDetecting.set(false);
      });
      return;
    }
    if (resolved.mode === "local") {
      batch(() => {
        setDaemonEndpoint(resolved.daemonHttpUrl ?? `http://${resolved.daemonHost ?? DEFAULT_DAEMON_HOST}`);
        daemonWsEndpoint.set(resolved.daemonWsUrl ?? null);
        appMode.set("local");
        webLocalMode.set(true);
        webModeUnknown.set(false);
        webConfigPrepopulated.set(false);
        cloudRestoring.set(false);
        webModeDetecting.set(false);
      });
      // Probe authenticated HTTP before opening WS: a bare Local Web visit has no cookie.
      try { await probeLocalWebAccess(); }
      catch { if (isCurrent()) lastError.set(t("connection.unreachable", { host: getDaemonHost() })); }
      if (isCurrent() && !localWebLocked()) connectDaemon();
      return;
    }
    batch(() => {
      appMode.set("cloud");
      webLocalMode.set(false);
      webModeUnknown.set(false);
      if (resolved.supabaseUrl && resolved.supabaseAnonKey) {
        cloudProjectConfig.set({ supabaseUrl: resolved.supabaseUrl, anonKey: resolved.supabaseAnonKey,
          cloudWebUrl: resolved.cloudWebUrl ?? "" });
        webConfigPrepopulated.set(true);
        webConfigOrigin.set(resolved.cloudWebUrl ?? "same-origin");
      }
      cloudRestoring.set(true);
      webModeDetecting.set(false);
    });
    await restoreCloudSession();
    if (!isCurrent()) return;
  } catch {
    if (!isCurrent()) return;
    await initLocale();
    if (!isCurrent()) return;
    // Discovery errors are recoverable on the same origin, never proof of Cloud mode.
    batch(() => {
      discoveryOrigin.set(currentWebOrigin());
      webModeUnknown.set(true);
      webLocalMode.set(false);
      connected.set(false);
      cloudRestoring.set(false);
      webModeDetecting.set(false);
    });
  }
}

/** Authenticated same-origin receipt check; never infer access from GET / or Host. */
async function probeLocalWebAccess(): Promise<void> {
  const currentOrigin = captureDaemonOrigin();
  const response = await daemonFetch("/v1/tasks");
  if (!currentOrigin() || !isWebLocalMode()) return;
  if (response.status === 401) {
    localWebLocked.set(true);
    stopLocalWs();
    connected.set(false);
    return;
  }
  if (!response.ok) throw new Error(t("connection.unreachable", { host: getDaemonHost() }));
  const list = await response.json() as TaskItem[];
  if (!currentOrigin() || !isWebLocalMode()) return;
  localWebLocked.set(false);
  replaceTasks(list);
}

/** Exchange the user's daemon token for an HttpOnly cookie; never persist or log it. */
export async function unlockLocalWeb(token: string): Promise<boolean> {
  if (!isWebLocalMode() || localWebUnlocking()) return false;
  const generation = webBootGen;
  const sameOrigin = captureDaemonOrigin();
  const currentOrigin = () => generation === webBootGen && sameOrigin();
  localWebUnlocking.set(true);
  localWebUnlockError.set(null);
  try {
    if (!token.trim()) throw new Error(t("connection.token_required"));
    const response = await daemonFetch("/api/bootstrap", jsonPost({ token: token.trim() }));
    if (!response.ok) throw new Error(t("connection.unlock_failed"));
    requireDaemonOrigin(currentOrigin);
    await probeLocalWebAccess();
    requireDaemonOrigin(currentOrigin);
    if (localWebLocked()) throw new Error(t("connection.unlock_failed"));
    connectDaemon();
    return true;
  } catch (error) {
    if (currentOrigin()) localWebUnlockError.set(error instanceof Error ? error.message : String(error));
    return false;
  } finally { if (currentOrigin()) localWebUnlocking.set(false); }
}

export function retryWebBoot(): void {
  if (isWebTarget) void bootWebRuntime();
}

export function switchToCloudAuth(): void {
  if (!isWebTarget) return;
  webBootGen += 1;
  cloudAuthGen += 1;
  stopLocalWs();
  stopCloudConnection();
  batch(() => {
    appMode.set("cloud");
    webModeUnknown.set(false);
    webLocalMode.set(false);
    webModeDetecting.set(false);
    connected.set(false);
    cloudRestoring.set(true);
  });
  void restoreCloudSession();
}

interface LocalDaemonJson {
  host?: unknown;
  port?: unknown;
  token?: unknown;
}

function formatDaemonEndpointFromInfo(host: string, port: number): string | null {
  if (!Number.isInteger(port) || port <= 0 || port > 65535) return null;
  const trimmed = host.trim().replace(/^\[|\]$/g, "");
  let normalized: string;
  if (!trimmed || trimmed === "0.0.0.0") {
    normalized = "127.0.0.1";
  } else if (trimmed === "::" || trimmed === "::1") {
    normalized = "[::1]";
  } else if (trimmed.includes(":")) {
    normalized = `[${trimmed}]`;
  } else {
    normalized = trimmed;
  }
  return `http://${normalized}:${port}`;
}

async function loadLocalDaemonInfoFromDisk(): Promise<void> {
  if (isCloudOnlyTarget || explicitDaemonEndpoint) return;
  const previousUrl = daemonHttpUrl();
  try {
    const readFile = fs?.readFile;
    if (typeof readFile !== "function") return;

    const customDataDir = process.env.LIAN_DATA_DIR?.trim();
    let dataDir = customDataDir || "";
    if (!dataDir) {
      const home = typeof os?.homedir === "function" ? os.homedir() : "";
      if (!home) return;
      dataDir =
        typeof path?.join === "function" ? path.join(home, ".lian") : `${home}/.lian`;
    }
    const infoPath =
      typeof path?.join === "function"
        ? path.join(dataDir, "daemon.json")
        : `${dataDir}/daemon.json`;

    const raw = await readFile(infoPath, "utf8");
    const parsed = JSON.parse(raw) as LocalDaemonJson;

    // Do not let an in-flight disk read overwrite a new explicit user target.
    if (explicitDaemonEndpoint || daemonHttpUrl() !== previousUrl) return;
    if (typeof parsed.port !== "number") return;
    const fileHost =
      typeof parsed.host === "string" ? parsed.host : "127.0.0.1";
    const fileEndpoint = formatDaemonEndpointFromInfo(fileHost, parsed.port);
    if (!fileEndpoint) return;
    const fileToken =
      typeof parsed.token === "string" ? parsed.token.trim() : "";
    batch(() => {
      setDaemonEndpoint(fileEndpoint);
      if (!explicitDaemonToken) daemonToken.set(fileToken || null);
    });
  } catch {
    // Best-effort only: Web builds without fs, missing daemon.json, or restricted sandbox
  }
}

export function ensureConnected() {
  if (started) return;
  started = true;
  void initBootstrapPrefs();

  if (isWebTarget) {
    void bootWebRuntime();
    return;
  }

  if (!isCloudOnlyTarget) {
    const endpoint = process.env.LIAN_DAEMON_URL;
    if (endpoint) {
      try {
        setDaemonEndpoint(endpoint);
        explicitDaemonEndpoint = true;
      } catch (error) {
        lastError.set(String(error));
        return;
      }
    }
    const envToken = process.env.LIAN_DAEMON_TOKEN?.trim();
    if (envToken) setDaemonToken(envToken);
  }

  void initLocale();
  void checkUpdatesOnStartup();

  if (appMode() === "cloud") {
    void restoreCloudSession();
  } else if (!isCloudOnlyTarget && !explicitDaemonEndpoint) {
    void loadLocalDaemonInfoFromDisk().finally(() => {
      if (appMode() === "local" && !ws) {
        connectDaemon();
      }
    });
  } else {
    connectDaemon();
  }
}

export function setDaemonHostAndReconnect(host: string, token?: string | null) {
  const cleaned = host.trim().replace(/^ws:/i, "http:").replace(/^wss:/i, "https:");
  if (!cleaned) return;
  try {
    const previousUrl = daemonHttpUrl();
    const previousToken = daemonToken();
    batch(() => {
      setDaemonEndpoint(cleaned.includes("://") ? cleaned : `http://${cleaned}`);
      explicitDaemonEndpoint = true;
      if (token !== undefined) setDaemonToken(token);
    });
    if (daemonHttpUrl() !== previousUrl || daemonToken() !== previousToken || !connected()) {
      connectDaemon();
    } else {
      lastError.set(null);
    }
  } catch (error) {
    lastError.set(String(error));
  }
}

// ============================================================================
// Unified Mutations (works seamlessly in Local `liand` AND Cloud modes!)
// ============================================================================

export function triggerRefresh(sourceId: string) {
  if (appMode() === "cloud") {
    void syncCloudNow();
    return;
  }
  sendWs({ type: "trigger_refresh", source_id: sourceId });
}

export function refreshAllSources() {
  if (appMode() === "cloud") {
    void syncCloudNow();
    return;
  }
  for (const s of sources()) {
    if (s.enabled) {
      triggerRefresh(s.id);
    }
  }
}

export function dismissTask(taskId: string) {
  if (appMode() === "cloud") {
    const sess = cloudSession();
    const target = taskSignals.get(taskId)?.();
    if (!sess || !target || !connected()) {
      showFeedback({ ok: false, task_id: taskId, action_id: "dismiss", message: t("connection.mutation_offline") });
      return;
    }
    const generation = cloudAuthGen;
    void deleteCloudTask(sess, target.node_id, taskId).then((ok) => {
      if (generation !== cloudAuthGen || !isCloudMode()) return;
      if (ok) { removeTask(taskId); updateWaitingBadge(); }
      showFeedback({ ok, task_id: taskId, action_id: "dismiss", message: t(ok ? "connection.dismissed_view" : "connection.dismiss_failed") });
    });
    return;
  }
  sendWs({ type: "dismiss_task", task_id: taskId });
}

export function invokeTaskAction(taskId: string, actionId: string) {
  if (isMobileHost) {
    try {
      Haptics.impact("light");
    } catch {
      // ignore
    }
  }
  if (appMode() === "cloud") {
    const sess = cloudSession();
    const target = taskSignals.get(taskId)?.();
    if (!sess || !target || !connected()) {
      showFeedback({ ok: false, task_id: taskId, action_id: actionId, message: t("connection.mutation_offline") });
      return;
    }
    if (actionId.startsWith("admin") || actionId.startsWith("shell")) {
      showFeedback({
        ok: false,
        task_id: taskId,
        action_id: actionId,
        message: "Blocked: admin/shell actions are disabled via cloud relay",
      });
      return;
    }
    void dispatchCloudAction(target.node_id, taskId, actionId);
    return;
  }
  sendWs({ type: "invoke_action", task_id: taskId, action_id: actionId });
}

/** Relay queue acceptance is not remote execution; the workstation returns action_result separately. */
export async function dispatchCloudAction(nodeId: string, taskId: string, actionId: string): Promise<ActionResult> {
  const gen = cloudAuthGen;
  const sess = cloudSession();
  const unavailable = (): ActionResult => ({ ok: false, task_id: taskId, action_id: actionId,
    message: t("cloud.session_expired") });
  if (!isCloudMode() || !sess || !nodeId || !connected()) {
    const result = { ...unavailable(), message: t("connection.mutation_offline") };
    showFeedback(result);
    return result;
  }
  let result: ActionResult;
  try {
    const broadcast = rtClient?.broadcastAction(nodeId, taskId, actionId) ?? false;
    const queued = await queueDurableCloudAction(sess, nodeId, taskId, actionId);
    if (gen !== cloudAuthGen || !isCloudMode()) return unavailable();
    result = { ok: queued || broadcast, queued: queued || broadcast, task_id: taskId, action_id: actionId,
      message: queued || broadcast ? t("connection.action_queued", { action: actionId, node: nodeHostname(nodeId) ?? nodeId })
        : t("connection.queue_failed") };
  } catch (error) {
    if (gen !== cloudAuthGen) return unavailable();
    if (error instanceof CloudAuthExpiredError) {
      handleCloudFailure(error, gen);
      return unavailable();
    }
    result = { ok: false, task_id: taskId, action_id: actionId,
      message: error instanceof Error ? error.message : String(error) };
  }
  if (gen === cloudAuthGen) showFeedback(result);
  return result;
}

export function setWidgetViewLevel(
  boardId: string,
  widgetId: string,
  level: ViewLevel,
) {
  const board = boards().find((b) => b.id === boardId);
  if (!board) return;
  const updated: BoardConfig = {
    ...board,
    widgets: board.widgets.map((w) =>
      w.id === widgetId ? { ...w, view_level: level } : w,
    ),
  };

  if (appMode() === "cloud") {
    boards.update((list) => list.map((b) => (b.id === boardId ? updated : b)));
    const sess = cloudSession();
    if (sess) {
      void upsertCloudBoard(sess, updated);
    }
    rtClient?.broadcastBoardUpdate(updated);
    return;
  }
  sendWs({ type: "save_board", board: updated });
}

export function toggleSourceEnabled(sourceId: string) {
  const src = sources().find((s) => s.id === sourceId);
  if (!src) return;
  sendWs({ type: "save_source", source: { ...src, enabled: !src.enabled } });
}

export function togglePluginEnabled(pluginId: string, enabled: boolean) {
  sendWs({ type: "toggle_plugin", plugin_id: pluginId, enabled });
}

export function addCliSource(id: string, name: string, commandLine: string) {
  const parts = commandLine.trim().split(/\s+/).filter(Boolean);
  if (!id.trim() || !name.trim() || parts.length === 0) return;
  const src: SourceConfig = {
    id: id.trim().startsWith("cli.") ? id.trim() : `cli.${id.trim()}`,
    name: name.trim(),
    kind: "cli",
    enabled: true,
    interval_ms: 10000,
    timeout_ms: 5000,
    command: parts,
    mode: "poll",
    parser: "auto",
    tags: ["cli"],
  };
  sendWs({ type: "save_source", source: src });
}

export function addPeer(
  name: string,
  address: string,
  pairCode: string,
  sshTarget: string,
) {
  const cleanName = name.trim();
  const cleanAddr = address.trim();
  const cleanSsh = sshTarget.trim();
  if (!cleanName || (!cleanAddr && !cleanSsh)) return;

  const peer: PeerConfig = {
    id: "",
    name: cleanName,
    address: cleanAddr,
    transport: cleanSsh ? "ssh_tunnel" : "direct",
    ssh_target: cleanSsh || null,
    ssh_remote_port: cleanSsh ? 47291 : null,
    public_key: null,
    pair_code: pairCode.trim() || null,
    permission: "action",
    enabled: true,
  };
  sendWs({ type: "add_peer", peer });
}

export function removePeer(peerId: string) {
  sendWs({ type: "remove_peer", peer_id: peerId });
}

export async function fetchPairInfo() {
  try {
    const resp = await daemonFetch("/v1/nodes/pair-info");
    if (resp.ok) {
      const data = (await resp.json()) as PairInfo;
      pairInfo.set(data);
    }
  } catch {
    // ignore offline errors
  }
}

export async function inspectNodeBoards(nodeId: string) {
  remoteBoardsNodeId.set(nodeId);
  if (appMode() === "cloud") {
    remoteBoards.set(boards());
    return;
  }
  try {
    const resp = await daemonFetch(
      `/v1/nodes/${encodeURIComponent(nodeId)}/boards`,
    );
    if (resp.ok) {
      const data = (await resp.json()) as BoardConfig[];
      remoteBoards.set(data);
    } else {
      remoteBoards.set([]);
    }
  } catch {
    remoteBoards.set([]);
  }
}

export function clearRemoteBoardsView() {
  remoteBoardsNodeId.set(null);
  remoteBoards.set([]);
}

// Outcome-first REST actions share the existing Cookie/Bearer-authenticated transport.
async function daemonJson<T>(apiPath: string, init: RequestInit = {}, allowNotFound = false): Promise<T> {
  // Also protects entry points in shared, read-only widgets (Handoff/Distill/Explore).
  if (isCloudMode() || webModeUnknown()) throw new Error(t("cloud.local_only_feature"));
  const response = await daemonFetch(apiPath, init);
  if (response.status === 401 && isWebLocalMode()) {
    localWebLocked.set(true);
    stopLocalWs();
    connected.set(false);
    throw new Error(t("connection.unlock_required"));
  }
  const body = await response.json();
  if (!response.ok && !(allowNotFound && response.status === 404)) {
    const error = body as { error?: string; message?: string };
    throw new Error(error.error ?? error.message ?? `Daemon request failed (HTTP ${response.status})`);
  }
  return body as T;
}

function jsonPost(body: unknown): RequestInit {
  return { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) };
}

/** Async responses must not cross a daemon origin/authentication change. */
function captureDaemonOrigin() {
  const endpoint = daemonHttpUrl();
  const token = daemonToken();
  const mode = appMode();
  return () => daemonHttpUrl() === endpoint && daemonToken() === token && appMode() === mode;
}

function requireDaemonOrigin(isCurrent: () => boolean) {
  if (!isCurrent()) throw new Error(t("connection.origin_changed"));
}

function isOnboardingStatus(value: unknown): value is OnboardingStatus {
  if (!value || typeof value !== "object") return false;
  const status = value as Partial<OnboardingStatus>;
  return typeof status.completed === "boolean" && Array.isArray(status.tools)
    && status.tools.every((tool) => tool && typeof tool.id === "string" && typeof tool.name === "string"
      && typeof tool.detected === "boolean" && typeof tool.hooks_configured === "boolean"
      && typeof tool.can_configure_hooks === "boolean");
}

/** Unknown/404 responses are not evidence of a fresh installation. */
export async function fetchOnboardingDetect(): Promise<OnboardingStatus | null> {
  if (!isSmartSetupAvailable()) return null;
  const request = ++onboardingRequest;
  const currentOrigin = captureDaemonOrigin();
  onboardingLoading.set(true);
  onboardingError.set(null);
  try {
    const response = await daemonFetch("/v1/onboarding/detect");
    const body: unknown = response.ok ? await response.json() : null;
    const status = isOnboardingStatus(body) ? body : null;
    if (!currentOrigin() || request !== onboardingRequest) return null;
    onboardingStatus.set(status);
    if (!status) onboardingError.set(t("onboarding.detect_unavailable"));
    return status;
  } catch {
    if (currentOrigin() && request === onboardingRequest) {
      onboardingStatus.set(null);
      onboardingError.set(t("onboarding.detect_unavailable"));
    }
    return null;
  } finally {
    if (currentOrigin() && request === onboardingRequest) onboardingLoading.set(false);
  }
}

/** Called by the shell after local mode is known; local dismissal is authoritative. */
export async function maybeOpenOnboarding(): Promise<void> {
  if (!isSmartSetupAvailable()) return;
  const currentOrigin = captureDaemonOrigin();
  // If local Storage cannot be read, stay non-intrusive; explicit setup still works.
  const dismissed = await Storage.getItem(ONBOARDING_DONE_KEY).catch(() => "unknown");
  if (dismissed || !currentOrigin() || !isSmartSetupAvailable()) return;
  const status = await fetchOnboardingDetect();
  if (currentOrigin() && isSmartSetupAvailable() && status?.completed === false) onboardingOpen.set(true);
}

/** Explicit re-entry ignores the local dismissal marker but still respects the mode. */
export function openSmartSetup(): void {
  if (!isSmartSetupAvailable()) return;
  onboardingOpen.set(true);
  void fetchOnboardingDetect();
}

export function closeOnboarding(): void {
  if (!onboardingApplying()) onboardingOpen.set(false);
}

export async function applyOnboarding(req: OnboardingApplyRequest): Promise<OnboardingApplyResult> {
  if (!isSmartSetupAvailable()) throw new Error(t("onboarding.local_only"));
  if (onboardingApplying()) throw new Error(t("onboarding.applying"));
  const request = ++onboardingApplyRequest;
  const currentOrigin = captureDaemonOrigin();
  onboardingApplying.set(true);
  onboardingError.set(null);
  try {
    const result = await daemonJson<OnboardingApplyResult>("/v1/onboarding/apply", jsonPost(req));
    requireDaemonOrigin(currentOrigin);
    if (request !== onboardingApplyRequest) throw new Error(t("connection.origin_changed"));
    if (!result || typeof result.ok !== "boolean" || typeof result.completed !== "boolean"
      || !Array.isArray(result.configured) || !result.configured.every((id) => typeof id === "string")
      || !Array.isArray(result.errors) || !result.errors.every((error) => typeof error === "string")
      || (result.configured_count !== undefined && (!Number.isSafeInteger(result.configured_count) || result.configured_count < 0))
      || (result.detected_count !== undefined && (!Number.isSafeInteger(result.detected_count) || result.detected_count < 0))) {
      throw new Error(t("onboarding.apply_invalid"));
    }
    if (!result.ok || !result.completed || result.errors.length > 0) {
      onboardingError.set(result.errors.join("\n") || t("onboarding.apply_failed"));
      return result;
    }
    const configuredCount = result.configured_count ?? result.configured.length;
    const detectedToolsCount = result.detected_count ?? onboardingStatus()?.tools.filter((tool) => tool.detected).length ?? 0;
    const continuedEmpty = configuredCount === 0 && detectedToolsCount === 0;
    await Storage.setItem(ONBOARDING_DONE_KEY, "true");
    requireDaemonOrigin(currentOrigin);
    batch(() => {
      const status = onboardingStatus();
      if (status) onboardingStatus.set({ completed: true, tools: status.tools.map((tool) =>
        result.configured.includes(tool.id) ? { ...tool, hooks_configured: true } : tool) });
      if (req.dismiss_only || configuredCount === 0) onboardingOpen.set(false);
    });
    pushToast({
      message: t(continuedEmpty ? "onboarding.continued_empty" : req.dismiss_only ? "onboarding.skipped" : configuredCount === 0 ? "onboarding.continued" : "onboarding.complete"),
      kind: configuredCount === 0 || req.dismiss_only ? "info" : "success",
    });
    return result;
  } catch (error) {
    if (currentOrigin() && request === onboardingApplyRequest) onboardingError.set(String(error));
    throw error;
  } finally {
    if (currentOrigin() && request === onboardingApplyRequest) onboardingApplying.set(false);
  }
}

/** Safe verification: persist a real sample task/proof, without executing any command or claiming hook receipt. */
export async function emitSampleProof(): Promise<TaskItem> {
  if (!isSmartSetupAvailable()) throw new Error(t("onboarding.local_only"));
  const currentOrigin = captureDaemonOrigin();
  const id = "onboarding:sample-proof";
  const createdAt = Date.now();
  const task = await daemonJson<TaskItem>("/v1/tasks/emit", jsonPost({
    id, source_id: "onboarding.sample", kind: "custom", title: t("onboarding.sample_title"), status: "succeeded",
    summary: t("onboarding.sample_summary"), tags: ["lian.sample"], payload: {},
    artifacts: [{ id: `${id}:report`, task_id: id, kind: "report_md", title: t("onboarding.sample_title"),
      summary: t("onboarding.sample_summary"), preview: { markdown: t("onboarding.sample_markdown") }, created_at: createdAt }],
  }));
  requireDaemonOrigin(currentOrigin);
  if (task.id !== id || !task.artifacts?.some((artifact) => artifact.id === `${id}:report`)) {
    throw new Error(t("onboarding.sample_failed"));
  }
  upsertTask(task);
  return task;
}

export async function fetchSpaces(): Promise<SpaceRecord[]> {
  const request = ++spacesRequest;
  const revision = spacesRevision;
  const currentOrigin = captureDaemonOrigin();
  const list = await daemonJson<SpaceRecord[]>("/v1/spaces");
  if (currentOrigin() && request === spacesRequest && revision === spacesRevision) replaceSpaces(list);
  return list;
}

export async function fetchExploreCatalog(query?: string, category?: string): Promise<ExploreSpaceEntry[]> {
  const request = ++exploreRequest;
  const currentOrigin = captureDaemonOrigin();
  exploreLoading.set(true);
  try {
    const params = new URLSearchParams();
    if (query?.trim()) params.set("q", query.trim());
    if (category && category !== "all") params.set("category", category);
    const list = await daemonJson<ExploreSpaceEntry[]>(`/v1/explore?${params}`);
    if (currentOrigin() && request === exploreRequest) exploreCatalog.set(list);
    return list;
  } finally {
    if (request === exploreRequest) exploreLoading.set(false);
  }
}

export async function remixSpace(sourceId: string, opts: { new_slug?: string; name?: string; approve_permissions?: boolean } = {}): Promise<SpaceRecord> {
  const currentOrigin = captureDaemonOrigin();
  const space = await daemonJson<SpaceRecord>("/v1/spaces/remix", jsonPost({ source_id: sourceId, approve_permissions: false, ...opts }));
  requireDaemonOrigin(currentOrigin);
  upsertSpace(space);
  return space;
}

/** Detection is advisory; an unavailable/older daemon must leave template cloning usable. */
export async function fetchAvailableRemixAgents(): Promise<string[]> {
  const currentOrigin = captureDaemonOrigin();
  try {
    const result = await daemonJson<string[] | { agents: string[] }>("/v1/explore/agents");
    if (!currentOrigin()) return [];
    const agents = Array.isArray(result) ? result : result?.agents;
    return Array.isArray(agents) ? [...new Set(agents.filter((agent) => typeof agent === "string" && agent.trim()))] : [];
  } catch { return []; }
}

export interface AiRemixOptions {
  agent?: string;
  preview_only?: boolean;
  job_id?: string;
  commit_draft_id?: string;
  new_slug?: string;
  approve_new_permissions?: boolean;
  approved_exec?: string[][];
}

export async function aiRemixSpace(spaceId: string, prompt: string, opts: AiRemixOptions = {}): Promise<AiRemixResponse> {
  const currentOrigin = captureDaemonOrigin();
  const response = await daemonJson<AiRemixResponse>(`/v1/spaces/${encodeURIComponent(spaceId)}/ai-remix`,
    jsonPost({ prompt, approve_new_permissions: false, ...opts }));
  requireDaemonOrigin(currentOrigin);
  // A preview is staged evidence, not an installed Space or a permission grant.
  if (!opts.preview_only && response.ok && response.space) upsertSpace(response.space);
  return response;
}

export async function cancelAiRemix(jobId: string): Promise<void> {
  const currentOrigin = captureDaemonOrigin();
  await daemonJson<unknown>("/v1/explore/ai-remix/cancel", jsonPost({ job_id: jobId }));
  requireDaemonOrigin(currentOrigin);
}

export async function rollbackSpace(spaceId: string): Promise<SpaceRecord> {
  const currentOrigin = captureDaemonOrigin();
  const result = await daemonJson<{ ok: boolean; space?: SpaceRecord; error?: string }>(`/v1/spaces/${encodeURIComponent(spaceId)}/rollback`, { method: "POST" });
  requireDaemonOrigin(currentOrigin);
  if (!result.ok || !result.space) throw new Error(result.error || t("explore.ai_failed"));
  upsertSpace(result.space);
  return result.space;
}

export async function openLocalArtifact(artifactId: string): Promise<{ ok: boolean; message: string }> {
  const currentOrigin = captureDaemonOrigin();
  const result = await daemonJson<{ ok: boolean; message: string }>(`/v1/artifacts/${encodeURIComponent(artifactId)}/open`, { method: "POST" });
  requireDaemonOrigin(currentOrigin);
  return result;
}

export interface ArtifactContentResponse {
  ok: boolean;
  content?: string;
  truncated?: boolean;
  path?: string;
  error?: string;
}

/** Native Image cannot attach a Bearer header: read the same authenticated artifact route on demand. */
export async function fetchArtifactImage(taskId: string, artifactId: string): Promise<string> {
  const currentOrigin = captureDaemonOrigin();
  const response = await daemonFetch(`/v1/artifacts/file?task_id=${encodeURIComponent(taskId)}&artifact_id=${encodeURIComponent(artifactId)}`);
  if (!response.ok) throw new Error(t("artifact.preview_unavailable"));
  const mime = response.headers.get("Content-Type")?.split(";")[0] ?? "";
  if (!/^image\//i.test(mime)) throw new Error(t("artifact.preview_unavailable"));
  const bytes = await response.arrayBuffer();
  requireDaemonOrigin(currentOrigin);
  return `data:${mime};base64,${Buffer.from(bytes).toString("base64")}`;
}

export async function fetchArtifactContent(artifactId: string): Promise<ArtifactContentResponse> {
  const currentOrigin = captureDaemonOrigin();
  const result = await daemonJson<ArtifactContentResponse>(`/v1/artifacts/${encodeURIComponent(artifactId)}/content`);
  requireDaemonOrigin(currentOrigin);
  return result;
}

export async function approveSpacePermissions(spaceId: string, opts: { exec?: string[][]; approve_all?: boolean } = {}): Promise<SpaceRecord> {
  const currentOrigin = captureDaemonOrigin();
  const space = await daemonJson<SpaceRecord>(`/v1/spaces/${encodeURIComponent(spaceId)}/approve`, jsonPost({ exec: [], approve_all: false, ...opts }));
  requireDaemonOrigin(currentOrigin);
  upsertSpace(space);
  return space;
}

export async function removeSpace(spaceId: string): Promise<{ ok: boolean; id: string }> {
  const currentOrigin = captureDaemonOrigin();
  const result = await daemonJson<{ ok: boolean; id: string }>(`/v1/spaces/${encodeURIComponent(spaceId)}`, { method: "DELETE" });
  requireDaemonOrigin(currentOrigin);
  if (result.ok) replaceSpaces(allSpaces().filter((space) => space.manifest.id !== result.id || space.builtin));
  return result;
}

export async function distillTaskContext(taskId: string, spaceId?: string): Promise<ContextCapsule> {
  const currentOrigin = captureDaemonOrigin();
  const capsule = await daemonJson<ContextCapsule>("/v1/context/distill", jsonPost({ task_id: taskId, space_id: spaceId }));
  requireDaemonOrigin(currentOrigin);
  rememberCapsule(capsule);
  return capsule;
}

export interface HandoffRequest {
  task_id?: string;
  capsule_id?: string;
  target_agent: string;
  prompt?: string;
  launch?: boolean;
}
export async function handoffTask(req: HandoffRequest): Promise<HandoffResult> {
  const currentOrigin = captureDaemonOrigin();
  const result = await daemonJson<HandoffResult>("/v1/context/handoff", jsonPost({ launch: false, ...req }));
  requireDaemonOrigin(currentOrigin);
  if (result.capsule) rememberCapsule(result.capsule);
  return result;
}

export async function createReceipt(req: CreateReceiptRequest): Promise<ReceiptResult> {
  const currentOrigin = captureDaemonOrigin();
  const result = await daemonJson<ReceiptResult>("/v1/receipts", jsonPost(req));
  requireDaemonOrigin(currentOrigin);
  return result;
}

export async function fetchSpaceMemory(spaceId: string): Promise<SpaceContextSnapshot> {
  const currentOrigin = captureDaemonOrigin();
  const memory = await daemonJson<SpaceContextSnapshot>(`/v1/context/memory?space_id=${encodeURIComponent(spaceId)}`);
  if (currentOrigin()) for (const capsule of memory.capsules) rememberCapsule(capsule);
  return memory;
}

export function publishArtifact(req: PublishArtifactRequest): Promise<ArtifactItem> {
  return daemonJson<ArtifactItem>("/v1/artifacts", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(req),
  });
}

export async function archiveArtifact(artifactId: string, archived = true): Promise<ArchiveArtifactResult> {
  if (isCloudMode()) {
    const ownerId = artifactOwnerById.get(artifactId);
    let task = ownerId ? taskSignals.get(ownerId)?.() : undefined;
    // Archived artifacts leave the delivered index but remain on their owning task for Undo.
    if (!task) for (const entity of taskSignals.values()) {
      if (entity().artifacts?.some((artifact) => artifact.id === artifactId)) { task = entity(); break; }
    }
    if (!task) throw new Error("Artifact is no longer available.");
    const result = await dispatchCloudAction(task.node_id, task.id,
      `${archived ? "artifact_archive" : "artifact_restore"}:${artifactId}`);
    if (!result.ok) throw new Error(result.message);
    return { ok: result.ok, id: artifactId, archived };
  }
  return daemonJson<ArchiveArtifactResult>(`/v1/artifacts/${encodeURIComponent(artifactId)}/archive`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ archived }),
  });
}

export function restoreArtifact(artifactId: string): Promise<ArchiveArtifactResult> {
  return archiveArtifact(artifactId, false);
}

export async function resolveDecision(decisionId: string, optionId: string, note?: string): Promise<ActionResult> {
  if (isCloudMode()) {
    for (const entity of taskSignals.values()) {
      const task = entity();
      if (task.decision?.id === decisionId) {
        return dispatchCloudAction(task.node_id, task.id, `decision_resolve:${decisionId}:${optionId}`);
      }
    }
    return { ok: false, task_id: "", action_id: "decision_resolve", message: "Decision is no longer available." };
  }
  const currentOrigin = captureDaemonOrigin();
  const response = await daemonJson<{ ok: boolean; focused?: boolean; cleared?: boolean; message: string; task_id?: string; action_id?: string }>(`/v1/decisions/${encodeURIComponent(decisionId)}/resolve`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ option_id: optionId, note }),
  });
  requireDaemonOrigin(currentOrigin);
  const result: ActionResult = { ...response, task_id: response.task_id ?? taskOrder().find((id) => getTaskSignal(id)?.().decision?.id === decisionId) ?? "",
    action_id: response.action_id ?? optionId };
  // Never clear or resolve optimistically: only daemon task updates carry consent truth.
  showFeedback(result);
  return result;
}

export function fetchTaskRaw(taskId: string): Promise<TaskRawResponse> {
  const entity = taskSignals.get(taskId);
  const task = entity?.();
  if (task?.raw !== undefined) {
    return Promise.resolve({ id: taskId, raw: task.raw ?? null, payload: task.payload });
  }
  const existing = pendingRawRequests.get(taskId);
  if (existing) return existing;
  const endpoint = daemonHttpUrl();
  const token = daemonToken();
  const pending: Promise<TaskRawResponse> = daemonJson<TaskRawResponse>(`/v1/tasks/${encodeURIComponent(taskId)}/raw`)
    .then((raw) => {
      if (raw.id !== taskId) throw new Error("Raw response task ID does not match the request");
      // Never resurrect a removed task or merge an old origin's response after reconnect.
      if (entity && taskSignals.get(taskId) === entity
        && daemonHttpUrl() === endpoint && daemonToken() === token) {
        const current = entity();
        if (current.updated_at !== task?.updated_at) throw new Error(t("connection.raw_advanced"));
        entity.set({ ...current, raw: raw.raw, payload: { ...current.payload, ...raw.payload } });
      }
      return raw;
    })
    .finally(() => {
      if (pendingRawRequests.get(taskId) === pending) pendingRawRequests.delete(taskId);
    });
  pendingRawRequests.set(taskId, pending);
  return pending;
}

export async function focusNextWaiting(): Promise<ActionResult> {
  const result = await daemonJson<ActionResult>("/v1/tasks/focus-waiting", { method: "POST" }, true);
  showFeedback(result);
  return result;
}

export function formatRelativeTime(tsMs: number, now: number = nowTick()): string {
  const seconds = Math.max(0, Math.floor((now - tsMs) / 1000));
  if (seconds < 5) return t("time.just_now");
  if (seconds < 60) return t("time.seconds_ago", { n: seconds });
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return t("time.minutes_ago", { n: minutes });
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return t("time.hours_ago", { n: hours });
  return t("time.days_ago", { n: Math.floor(hours / 24) });
}
