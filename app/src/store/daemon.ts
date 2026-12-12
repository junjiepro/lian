import {
  batch,
  computed,
  type NotificationPermission,
  Notifications,
  platform,
  signal,
} from "nsh";
import fs from "fs/promises";
import os from "os";
import path from "path";
import process from "process";
import { Haptics, isAvailable as isMobileHost } from "nsh/mobile";
import {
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
  type StoredCloudProjectConfig,
  type StoredCloudSession,
  supabaseAuthRequest,
  SupabaseRealtimeClient,
  supabaseSignOut,
  syncAppWaitingBadge,
  upsertCloudBoard,
} from "./cloud";
import { formatRelativeTimeLocalized, initLocale } from "./locale";
import type {
  ActionResult,
  BoardConfig,
  CloudStatus,
  NodeInfo,
  PairInfo,
  PeerConfig,
  PluginInfo,
  SourceConfig,
  TaskItem,
  TaskSelector,
  TaskStatus,
  ViewLevel,
  WsServerFrame,
} from "./types";
import { checkUpdatesOnStartup, setWebConfigVersion } from "./updater";
import { discoverCloudWebConfig, resolveRuntimeWebConfig } from "./webConfig";

const DEFAULT_DAEMON_HOST = "127.0.0.1:47291";

export const isWebTarget = platform.os === "web";
export const isMobileTarget =
  platform.os === "ios" || platform.os === "android" || platform.idiom === "phone";
export const isCloudOnlyTarget = isWebTarget || isMobileTarget;

const appMode = signal<"local" | "cloud">(isCloudOnlyTarget ? "cloud" : "local");
const webModeDetecting = signal(isWebTarget);
const webLocalMode = signal(false);
const webConfigPrepopulated = signal(false);
const webConfigOrigin = signal<string | null>(null);
const daemonHost = signal(DEFAULT_DAEMON_HOST);
const daemonSecure = signal(false);
const daemonToken = signal<string | null>(null);
const daemonHttpUrl = () => `${daemonSecure() ? "https" : "http"}://${daemonHost()}`;

function daemonFetch(path: string, init: RequestInit = {}): Promise<Response> {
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
  batch(() => {
    if (originChanged) {
      daemonToken.set(null);
      explicitDaemonToken = false;
    }
    daemonHost.set(`${url.host}${url.pathname.replace(/\/+$/, "")}`);
    daemonSecure.set(url.protocol === "https:");
  });
}

const connected = signal(false);
const lastError = signal<string | null>(null);
const node = signal<NodeInfo | null>(null);
const nodes = signal<NodeInfo[]>([]);
const tasks = signal<TaskItem[]>([]);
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

const activeBoardId = signal<string>("agents");
const activeNodeFilter = signal<string>("all");
const selectedTaskId = signal<string | null>(null);
const showSourcesPanel = signal(false);
const showNodesPanel = signal(false);
const showCloudPanel = signal(false);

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

function companionPlatform(): "ios" | "android" | "web" {
  if (platform.os === "ios") return "ios";
  if (platform.os === "android") return "android";
  return "web";
}

// Public read accessors
export const getAppMode = () => appMode();
export const isCloudMode = () => appMode() === "cloud";
export const isWebModeDetecting = () => webModeDetecting();
export const isWebLocalMode = () => webLocalMode();
export const isWebConfigPrepopulated = () => webConfigPrepopulated();
export const getWebConfigOrigin = () => webConfigOrigin();
export const getDaemonHost = () => daemonHost();
export const getDaemonToken = () => daemonToken();
export function setDaemonToken(token: string | null) {
  explicitDaemonToken = true;
  daemonToken.set(token?.trim() || null);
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
export const isSourcesPanelOpen = () => showSourcesPanel();
export const isNodesPanelOpen = () => showNodesPanel();
export const isCloudPanelOpen = () => showCloudPanel();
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
  return tasks().find((t) => t.id === id) ?? null;
});

export const waitingTasks = computed<TaskItem[]>(() =>
  tasks().filter((t) => t.status === "waiting_input"),
);

export const runningTasks = computed<TaskItem[]>(() =>
  tasks().filter((t) => t.status === "running"),
);

export const failedTasks = computed<TaskItem[]>(() =>
  tasks().filter((t) => t.status === "failed"),
);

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
  return tasks().filter((t) => t.parent_id === parentId);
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
  const count = tasks().filter((t) => t.status === "waiting_input").length;
  void syncAppWaitingBadge(count);
}

// UI state mutations
export function selectBoard(id: string) {
  activeBoardId.set(id);
}

export function setActiveNodeFilter(nodeId: string) {
  activeNodeFilter.set(nodeId);
}

export function selectTask(id: string | null) {
  selectedTaskId.set(id);
}

export function setSourcesPanelOpen(open: boolean) {
  showSourcesPanel.set(open);
  if (open) {
    showNodesPanel.set(false);
    showCloudPanel.set(false);
  }
}

export function setNodesPanelOpen(open: boolean) {
  showNodesPanel.set(open);
  if (open) {
    showSourcesPanel.set(false);
    showCloudPanel.set(false);
    if (appMode() === "local") {
      void fetchPairInfo();
    }
  }
}

export function setCloudPanelOpen(open: boolean) {
  showCloudPanel.set(open);
  if (open) {
    showSourcesPanel.set(false);
    showNodesPanel.set(false);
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
  appMode.set(mode);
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

function sendWs(payload: unknown) {
  if (ws && ws.readyState === WebSocket.OPEN) {
    ws.send(JSON.stringify(payload));
  }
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
        tasks.set(sortTasks(frame.tasks));
        boards.set(frame.boards);
        sources.set(frame.sources);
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
      tasks.update((list) => {
        const next = list.filter((t) => t.id !== frame.task.id);
        next.push(frame.task);
        return sortTasks(next);
      });
      break;
    case "task_remove":
      tasks.update((list) => list.filter((t) => t.id !== frame.id));
      if (selectedTaskId() === frame.id) {
        selectedTaskId.set(null);
      }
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

  const baseWsUrl = `${daemonSecure() ? "wss" : "ws"}://${daemonHost()}/v1/ws`;
  const token = daemonToken();
  const url = token ? `${baseWsUrl}?token=${encodeURIComponent(token)}` : baseWsUrl;
  try {
    const socket = new WebSocket(url);
    ws = socket;

    socket.onopen = () => {
      if (ws !== socket) return;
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

async function applyCloudSnapshot(sess: StoredCloudSession) {
  const fresh = await refreshCloudSessionIfNeeded(sess);
  if (fresh.accessToken !== sess.accessToken) {
    cloudSession.set(fresh);
    rtClient?.updateSession(fresh);
  }

  const snap = await fetchCloudSnapshot(fresh);
  const now = Date.now();

  batch(() => {
    connected.set(true);
    lastError.set(null);
    nodes.set(snap.nodes);
    boards.set(snap.boards);
    tasks.set(sortTasks(snap.tasks));
    if (
      snap.boards.length > 0 &&
      !snap.boards.some((b) => b.id === activeBoardId())
    ) {
      activeBoardId.set(snap.boards[0].id);
    }
    const prevStatus = cloudStatus();
    cloudStatus.set(
      buildCloudStatusFromSession(
        fresh,
        prevStatus?.realtime_connected ?? false,
        snap.nodes.length,
        now,
        null,
      ),
    );
  });

  if (!cloudBootSnapshotLoaded) {
    for (const t of snap.tasks) {
      prevTaskStatusById.set(t.id, t.status);
    }
    cloudBootSnapshotLoaded = true;
  } else {
    for (const t of snap.tasks) {
      maybeAlertWaitingTask(t);
    }
  }
  updateWaitingBadge();
}

function startCloudConnection(sess: StoredCloudSession) {
  stopCloudConnection();
  cloudSession.set(sess);
  cloudStatus.set(buildCloudStatusFromSession(sess, false, 0, null, null));

  void applyCloudSnapshot(sess).catch((e) => {
    const msg = e instanceof Error ? e.message : String(e);
    lastError.set(`Cloud sync failed: ${msg}`);
  });

  void registerCompanionDevice(sess, companionPlatform(), alertsEnabled());

  rtClient = new SupabaseRealtimeClient(sess, {
    onConnected: (isLive) => {
      const cur = cloudSession();
      if (!cur) return;
      const prev = cloudStatus();
      cloudStatus.set(
        buildCloudStatusFromSession(
          cur,
          isLive,
          nodes().length,
          prev?.last_sync_at ?? null,
          prev?.last_error ?? null,
        ),
      );
    },
    onTaskUpsert: (task) => {
      maybeAlertWaitingTask(task);
      tasks.update((list) => {
        const next = list.filter((t) => t.id !== task.id);
        next.push(task);
        return sortTasks(next);
      });
      updateWaitingBadge();
    },
    onTaskRemove: (id) => {
      prevTaskStatusById.delete(id);
      tasks.update((list) => list.filter((t) => t.id !== id));
      if (selectedTaskId() === id) {
        selectedTaskId.set(null);
      }
      updateWaitingBadge();
    },
    onBoardUpdated: (board) => {
      boards.update((list) => {
        const idx = list.findIndex((b) => b.id === board.id);
        if (idx >= 0) {
          const copy = [...list];
          copy[idx] = board;
          return copy;
        }
        return [...list, board];
      });
    },
    onActionResult: (res) => {
      showFeedback(res);
    },
  });
  rtClient.connect();

  // Reconcile Control Plane snapshot every 15s (keeps node online freshness & fallback updates)
  cloudSyncTimer = setInterval(() => {
    const cur = cloudSession();
    if (!cur) return;
    void applyCloudSnapshot(cur).catch((e) => {
      const msg = e instanceof Error ? e.message : String(e);
      lastError.set(`Cloud sync warning: ${msg}`);
    });
  }, 15_000);
}

async function restoreCloudSession() {
  cloudRestoring.set(true);
  try {
    const saved = await loadStoredCloudSession();
    if (saved) {
      const fresh = await refreshCloudSessionIfNeeded(saved);
      startCloudConnection(fresh);
    }
  } finally {
    cloudRestoring.set(false);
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
): Promise<boolean> {
  cloudAuthLoading.set(true);
  cloudAuthError.set(null);
  try {
    let resolvedUrl = supabaseUrl.trim();
    let resolvedKey = anonKey.trim();
    let resolvedWebUrl = cloudWebUrl?.trim() || "";

    if ((!resolvedUrl || !resolvedKey) && resolvedWebUrl) {
      const discovered = await discoverCloudWebConfig(resolvedWebUrl);
      resolvedUrl = discovered.supabaseUrl;
      resolvedKey = discovered.supabaseAnonKey;
      resolvedWebUrl = discovered.cloudWebUrl;
    }

    const sess = await supabaseAuthRequest(
      mode,
      email,
      password,
      resolvedUrl,
      resolvedKey,
      resolvedWebUrl || undefined,
    );
    cloudProjectConfig.set({
      supabaseUrl: sess.supabaseUrl,
      anonKey: sess.anonKey,
      cloudWebUrl: sess.cloudWebUrl ?? resolvedWebUrl,
    });
    startCloudConnection(sess);
    return true;
  } catch (e) {
    cloudAuthError.set(e instanceof Error ? e.message : String(e));
    return false;
  } finally {
    cloudAuthLoading.set(false);
  }
}

export async function cloudSignOut(): Promise<void> {
  const sess = cloudSession();
  stopCloudConnection();
  await supabaseSignOut(sess);
  batch(() => {
    cloudSession.set(null);
    cloudStatus.set(null);
    connected.set(false);
    nodes.set([]);
    tasks.set([]);
    boards.set([]);
    selectedTaskId.set(null);
    activeNodeFilter.set("all");
    lastError.set(null);
  });
  void syncAppWaitingBadge(0);
}

export async function syncCloudNow(): Promise<void> {
  const sess = cloudSession();
  if (!sess) return;
  try {
    await applyCloudSnapshot(sess);
    showFeedback({
      ok: true,
      task_id: "cloud",
      action_id: "sync",
      message: `Synced ${nodes().length} nodes & ${tasks().length} tasks`,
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
  const [cfg, alerts] = await Promise.all([
    loadCloudProjectConfig(),
    loadAlertsEnabled(),
  ]);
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
  webModeDetecting.set(true);
  try {
    const resolved = await resolveRuntimeWebConfig();
    await initLocale(resolved.defaultLocale);
    setWebConfigVersion(resolved.appVersion);

    if (resolved.mode === "local") {
      batch(() => {
        appMode.set("local");
        webLocalMode.set(true);
        webConfigPrepopulated.set(false);
        if (resolved.daemonHost) {
          daemonHost.set(resolved.daemonHost);
        }
        cloudRestoring.set(false);
        webModeDetecting.set(false);
      });
      connectDaemon();
      return;
    }

    batch(() => {
      appMode.set("cloud");
      webLocalMode.set(false);
      if (resolved.supabaseUrl && resolved.supabaseAnonKey) {
        cloudProjectConfig.set({
          supabaseUrl: resolved.supabaseUrl,
          anonKey: resolved.supabaseAnonKey,
          cloudWebUrl: resolved.cloudWebUrl ?? "",
        });
        webConfigPrepopulated.set(true);
        webConfigOrigin.set(resolved.cloudWebUrl ?? "same-origin");
      }
      webModeDetecting.set(false);
    });
    await restoreCloudSession();
  } catch {
    await initLocale();
    batch(() => {
      appMode.set("cloud");
      webModeDetecting.set(false);
    });
    await restoreCloudSession();
  }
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
    const target = tasks().find((t) => t.id === taskId);
    tasks.update((list) => list.filter((t) => t.id !== taskId));
    if (selectedTaskId() === taskId) selectedTaskId.set(null);
    updateWaitingBadge();
    if (sess && target) {
      void deleteCloudTask(sess, target.node_id, taskId);
    }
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
    const target = tasks().find((t) => t.id === taskId);
    if (!sess || !target) return;
    if (actionId.startsWith("admin") || actionId.startsWith("shell")) {
      showFeedback({
        ok: false,
        task_id: taskId,
        action_id: actionId,
        message: "Blocked: admin/shell actions are disabled via cloud relay",
      });
      return;
    }
    rtClient?.broadcastAction(target.node_id, taskId, actionId);
    void queueDurableCloudAction(sess, target.node_id, taskId, actionId).then((ok) => {
      showFeedback({
        ok: true,
        task_id: taskId,
        action_id: actionId,
        message: ok
          ? `Dispatched \`${actionId}\` to @${nodeHostname(target.node_id) ?? target.node_id}`
          : `Broadcast \`${actionId}\` via Supabase Realtime`,
      });
    });
    return;
  }
  sendWs({ type: "invoke_action", task_id: taskId, action_id: actionId });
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

export function formatRelativeTime(tsMs: number): string {
  return formatRelativeTimeLocalized(tsMs);
}
