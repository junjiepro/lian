import { Notifications, Storage } from "nsh";
import type {
  ActionResult,
  AgentTelemetry,
  ArtifactItem,
  BoardConfig,
  DecisionPrompt,
  MetricKv,
  NodeInfo,
  TaskAction,
  TaskItem,
  TaskSeverity,
  TaskStatus,
} from "./types";

/** Placeholder example shown in Supabase Project URL inputs (no hardcoded project default). */
export const SUPABASE_URL_PLACEHOLDER = "https://<project-ref>.supabase.co";

const STORAGE_SESSION_KEY = "lian.cloud.session.v1";
const STORAGE_CONFIG_KEY = "lian.cloud.config.v1";
const STORAGE_DEVICE_ID_KEY = "lian.cloud.device.v1";
const STORAGE_ALERTS_KEY = "lian:cloud:alerts_enabled";

export async function loadAlertsEnabled(): Promise<boolean> {
  try {
    const raw = await Storage.getItem(STORAGE_ALERTS_KEY);
    if (raw === "false") return false;
  } catch {
    // ignore
  }
  return true;
}

export async function saveAlertsEnabled(enabled: boolean): Promise<void> {
  try {
    await Storage.setItem(STORAGE_ALERTS_KEY, enabled ? "true" : "false");
  } catch {
    // ignore
  }
}

export interface StoredCloudProjectConfig {
  supabaseUrl: string;
  anonKey: string;
  cloudWebUrl?: string;
}

export async function loadCloudProjectConfig(): Promise<StoredCloudProjectConfig> {
  try {
    const raw = await Storage.getItem(STORAGE_CONFIG_KEY);
    if (raw) {
      const parsed = JSON.parse(raw) as Partial<StoredCloudProjectConfig>;
      return {
        supabaseUrl: parsed.supabaseUrl?.trim() || "",
        anonKey: parsed.anonKey?.trim() || "",
        cloudWebUrl: parsed.cloudWebUrl?.trim() || "",
      };
    }
  } catch {
    // ignore
  }
  return { supabaseUrl: "", anonKey: "", cloudWebUrl: "" };
}

export async function saveCloudProjectConfig(cfg: StoredCloudProjectConfig): Promise<void> {
  try {
    await Storage.setItem(
      STORAGE_CONFIG_KEY,
      JSON.stringify({
        supabaseUrl: cfg.supabaseUrl.trim(),
        anonKey: cfg.anonKey.trim(),
        cloudWebUrl: cfg.cloudWebUrl?.trim() || "",
      }),
    );
  } catch {
    // ignore
  }
}

export async function getOrCreateDeviceId(): Promise<string> {
  try {
    const existing = await Storage.getItem(STORAGE_DEVICE_ID_KEY);
    if (existing && existing.length > 0) return existing;
    const generated = `dev-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
    await Storage.setItem(STORAGE_DEVICE_ID_KEY, generated);
    return generated;
  } catch {
    return `dev-ephemeral-${Date.now().toString(36)}`;
  }
}

export interface StoredCloudSession {
  supabaseUrl: string;
  anonKey: string;
  cloudWebUrl?: string;
  accessToken: string;
  refreshToken: string;
  expiresAt: number;
  userId: string;
  email: string;
}

/** A rejected refresh grant or REST token requires signing in again, not an empty workspace. */
export class CloudAuthExpiredError extends Error {
  readonly code = "CLOUD_AUTH_EXPIRED";
  constructor() {
    super("Cloud session expired");
    this.name = "CloudAuthExpiredError";
  }
}

export type CloudAuthResult =
  | { kind: "signed_in"; session: StoredCloudSession }
  | { kind: "confirm_email"; email: string };

export interface CloudSnapshotData {
  nodes: NodeInfo[];
  boards: BoardConfig[];
  tasks: TaskItem[];
}

export interface CloudRealtimeHandlers {
  onConnected: (connected: boolean) => void;
  onTaskUpsert: (task: TaskItem) => void;
  onTaskRemove: (id: string) => void;
  onBoardUpdated?: (board: BoardConfig) => void;
  onActionResult: (result: ActionResult) => void;
}

export async function loadStoredCloudSession(): Promise<StoredCloudSession | null> {
  try {
    const raw = await Storage.getItem(STORAGE_SESSION_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as StoredCloudSession;
    if (!parsed.accessToken || !parsed.userId || !parsed.supabaseUrl || !parsed.anonKey) {
      return null;
    }
    return parsed;
  } catch {
    return null;
  }
}

export async function saveStoredCloudSession(sess: StoredCloudSession): Promise<void> {
  try {
    await Storage.setItem(STORAGE_SESSION_KEY, JSON.stringify(sess));
  } catch {
    // Storage quota or unavailable in headless test runner
  }
}

export async function clearStoredCloudSession(): Promise<void> {
  try {
    await Storage.removeItem(STORAGE_SESSION_KEY);
  } catch {
    // ignore
  }
}

export async function supabaseAuthRequest(
  mode: "login" | "signup",
  email: string,
  password: string,
  supabaseUrl: string,
  anonKey: string,
  cloudWebUrl?: string,
): Promise<CloudAuthResult> {
  const base = supabaseUrl.trim().replace(/\/+$/, "");
  const key = anonKey.trim();
  const webOrigin = cloudWebUrl?.trim().replace(/\/+$/, "") || "";
  if (!base) {
    throw new Error("Please enter your Supabase Project URL.");
  }
  if (!key) {
    throw new Error("Please enter the Supabase publishable / anon key.");
  }

  const endpoint =
    mode === "signup"
      ? `${base}/auth/v1/signup`
      : `${base}/auth/v1/token?grant_type=password`;

  const resp = await fetch(endpoint, {
    method: "POST",
    headers: {
      apikey: key,
      "Content-Type": "application/json",
    },
    body: JSON.stringify({
      email: email.trim(),
      password,
    }),
  });

  const body = (await resp.json().catch(() => ({}))) as Record<string, unknown>;
  if (!resp.ok) {
    const msg =
      (typeof body.error_description === "string" && body.error_description) ||
      (typeof body.msg === "string" && body.msg) ||
      (typeof body.message === "string" && body.message) ||
      `Auth failed (HTTP ${resp.status})`;
    throw new Error(msg);
  }

  const accessToken = typeof body.access_token === "string" ? body.access_token : "";
  if (!accessToken) {
    if (mode === "signup") return { kind: "confirm_email", email: email.trim() };
    throw new Error("Auth response is missing an access token.");
  }

  const user = (body.user ?? {}) as Record<string, unknown>;
  const userId = typeof user.id === "string" ? user.id : "";
  const userEmail = typeof user.email === "string" ? user.email : email.trim();
  const refreshToken = typeof body.refresh_token === "string" ? body.refresh_token : "";
  const expiresIn = typeof body.expires_in === "number" ? body.expires_in : 3600;

  const session: StoredCloudSession = {
    supabaseUrl: base,
    anonKey: key,
    cloudWebUrl: webOrigin || undefined,
    accessToken,
    refreshToken,
    expiresAt: Date.now() + expiresIn * 1000,
    userId,
    email: userEmail,
  };
  // The daemon store owns persistence and guards it against sign-out/new sign-in.
  return { kind: "signed_in", session };
}

/** Request a recovery email without revealing whether an account exists. */
export async function requestCloudPasswordReset(
  supabaseUrl: string,
  anonKey: string,
  email: string,
): Promise<void> {
  const base = supabaseUrl.trim().replace(/\/+$/, "");
  const key = anonKey.trim();
  if (!base || !key) throw new Error("Configure your Supabase project before requesting a reset.");
  const resp = await fetch(`${base}/auth/v1/recover`, {
    method: "POST",
    headers: { apikey: key, "Content-Type": "application/json" },
    body: JSON.stringify({ email: email.trim() }),
  });
  if (!resp.ok) {
    const body = await resp.json().catch(() => ({})) as Record<string, unknown>;
    throw new Error(authErrorMessage(body, `Password reset failed (HTTP ${resp.status})`));
  }
}

function authErrorMessage(body: Record<string, unknown>, fallback: string): string {
  for (const key of ["error_description", "msg", "message"]) {
    if (typeof body[key] === "string") return body[key];
  }
  return fallback;
}

export async function refreshCloudSessionIfNeeded(
  sess: StoredCloudSession,
): Promise<StoredCloudSession> {
  if (Date.now() + 120_000 < sess.expiresAt) return sess;
  if (!sess.refreshToken) {
    if (Date.now() >= sess.expiresAt) throw new CloudAuthExpiredError();
    return sess;
  }
  const resp = await fetch(`${sess.supabaseUrl}/auth/v1/token?grant_type=refresh_token`, {
    method: "POST",
    headers: {
      apikey: sess.anonKey,
      "Content-Type": "application/json",
    },
    body: JSON.stringify({ refresh_token: sess.refreshToken }),
  });
  const body = (await resp.json().catch(() => ({}))) as Record<string, unknown>;
  if (!resp.ok) {
    // A rejected refresh grant is terminal; network/5xx failures keep the cached snapshot.
    const code = String(body.error_code ?? body.code ?? body.error ?? "");
    const invalidGrant = resp.status === 400 && (code === "invalid_grant"
      || ["refresh_token_not_found", "refresh_token_already_used", "session_expired", "session_not_found"].includes(code)
      || /invalid.*(?:grant|refresh)|refresh.*(?:invalid|not found|already used)/i.test(authErrorMessage(body, "")));
    if (resp.status === 401 || resp.status === 403 || invalidGrant) throw new CloudAuthExpiredError();
    throw new Error(authErrorMessage(body, `Token refresh failed (HTTP ${resp.status})`));
  }
  if (typeof body.access_token !== "string" || !body.access_token) {
    throw new Error("Token refresh response is missing an access token.");
  }
  const refreshed: StoredCloudSession = {
    ...sess,
    accessToken: body.access_token,
    refreshToken:
      typeof body.refresh_token === "string" ? body.refresh_token : sess.refreshToken,
    expiresAt:
      Date.now() + (typeof body.expires_in === "number" ? body.expires_in : 3600) * 1000,
  };
  return refreshed;
}

export async function supabaseSignOut(sess: StoredCloudSession | null): Promise<void> {
  if (sess) {
    try {
      await fetch(`${sess.supabaseUrl}/auth/v1/logout?scope=local`, {
        method: "POST",
        headers: {
          apikey: sess.anonKey,
          Authorization: `Bearer ${sess.accessToken}`,
        },
      });
    } catch {
      // Best effort
    }
  }
  // Local session clearing is immediate, serialized and generation-guarded by the store.
}

function defaultCloudBoards(): BoardConfig[] {
  return [
    {
      id: "agents",
      name: "Agent Focus",
      description: "Live coding agents synced from all logged-in nodes",
      layout: "columns",
      widgets: [
        {
          id: "w-all-agents",
          title_override: "AI Agents (Orca / Claude / Codex)",
          selector: {
            node_ids: [],
            source_ids: ["orca", "claude-code", "codex"],
            kinds: [],
            statuses: [],
            tags: [],
          },
          view_level: "detail",
          renderer: "auto",
          col_span: 2,
          sort_order: 0,
        },
        {
          id: "w-all-other",
          title_override: "Systems & CLI Sources",
          selector: {
            node_ids: [],
            source_ids: ["sysinfo", "cli.", "plugin.", "custom"],
            kinds: [],
            statuses: [],
            tags: [],
          },
          view_level: "compact",
          renderer: "auto",
          col_span: 1,
          sort_order: 1,
        },
      ],
    },
    {
      id: "overview",
      name: "All Tasks",
      description: "Unified cross-node task feed from Supabase Cloud",
      layout: "list",
      widgets: [
        {
          id: "w-everything",
          title_override: "All Cloud Tasks",
          selector: {
            node_ids: [],
            source_ids: [],
            kinds: [],
            statuses: [],
            tags: [],
          },
          view_level: "compact",
          renderer: "auto",
          col_span: 2,
          sort_order: 0,
        },
      ],
    },
  ];
}

export async function fetchCloudSnapshot(
  sess: StoredCloudSession,
): Promise<CloudSnapshotData> {
  const headers = {
    apikey: sess.anonKey,
    Authorization: `Bearer ${sess.accessToken}`,
  };

  const [nodesRes, boardsRes, tasksRes] = await Promise.all([
    fetch(`${sess.supabaseUrl}/rest/v1/lian_nodes?select=*&order=last_seen_at.desc`, {
      headers,
    }),
    fetch(`${sess.supabaseUrl}/rest/v1/lian_boards?select=*&order=board_id.asc`, {
      headers,
    }),
    fetch(`${sess.supabaseUrl}/rest/v1/lian_task_snapshots?select=*&order=updated_at.desc`, {
      headers,
    }),
  ]);

  const responses = [nodesRes, boardsRes, tasksRes];
  if (responses.some((resp) => resp.status === 401 || resp.status === 403)) {
    throw new CloudAuthExpiredError();
  }
  const failed = responses.find((resp) => !resp.ok);
  if (failed) throw new Error(`Cloud snapshot failed (HTTP ${failed.status})`);
  const [nodesRows, boardsRows, tasksRows] = await Promise.all(responses.map(async (resp) => {
    const rows: unknown = await resp.json();
    if (!Array.isArray(rows)) throw new Error("Cloud snapshot response must contain rows.");
    return rows as Record<string, unknown>[];
  }));

  const nodes: NodeInfo[] = nodesRows.map((r) => {
    const lastSeenMs =
      typeof r.last_seen_at === "string" ? Date.parse(r.last_seen_at) : Number.NaN;
    const isFresh = Number.isFinite(lastSeenMs) ? Date.now() - lastSeenMs < 90_000 : true;
    return {
      node_id: String(r.node_id ?? ""),
      hostname: String(r.hostname ?? "node"),
      os: String(r.os ?? "unknown"),
      arch: String(r.arch ?? "unknown"),
      version: String(r.version ?? "0.1.0"),
      online: Boolean(r.online) && isFresh,
      is_local: false,
      public_key: typeof r.public_key === "string" ? r.public_key : null,
      address: "supabase://cloud",
      permission:
        r.permission === "read" || r.permission === "admin" ? r.permission : "action",
    };
  });

  const boards: BoardConfig[] =
    boardsRows.length > 0
      ? boardsRows.map((r) => ({
          id: String(r.board_id ?? "board"),
          name: String(r.name ?? "Board"),
          description: typeof r.description === "string" ? r.description : null,
          layout:
            r.layout === "grid" || r.layout === "list" || r.layout === "hud"
              ? r.layout
              : "columns",
          widgets: Array.isArray(r.widgets_json) ? (r.widgets_json as BoardConfig["widgets"]) : [],
        }))
      : defaultCloudBoards();

  const tasks: TaskItem[] = tasksRows.map((r) => {
    const rawArtifacts = r.artifacts_json ?? r.artifacts;
    const rawDecision = r.decision_json ?? r.decision;
    const rawTelemetry = r.telemetry_json ?? r.telemetry;
    return {
      id: String(r.task_id ?? ""),
      node_id: String(r.node_id ?? ""),
      source_id: String(r.source_id ?? "cloud"),
      parent_id: typeof r.parent_id === "string" ? r.parent_id : null,
      space_id: typeof r.space_id === "string" ? r.space_id : null,
      kind: String(r.kind ?? "custom"),
      title: String(r.title ?? r.task_id ?? "Task"),
      status: (String(r.status ?? "unknown") as TaskStatus),
      severity: (String(r.severity ?? "info") as TaskSeverity),
      progress: null,
      tags: Array.isArray(r.tags) ? (r.tags as string[]) : [],
      badge: String(r.badge ?? ""),
      summary: String(r.summary ?? ""),
      metrics: Array.isArray(r.metrics_json) ? (r.metrics_json as MetricKv[]) : [],
      payload: { via: "supabase_cloud" },
      raw: null,
      actions: Array.isArray(r.actions_json) ? (r.actions_json as TaskAction[]) : [],
      artifacts: Array.isArray(rawArtifacts) ? (rawArtifacts as ArtifactItem[]) : undefined,
      decision:
        rawDecision && typeof rawDecision === "object"
          ? (rawDecision as DecisionPrompt)
          : null,
      telemetry:
        rawTelemetry && typeof rawTelemetry === "object"
          ? (rawTelemetry as AgentTelemetry)
          : null,
      context_capsule_id:
        typeof r.context_capsule_id === "string" ? r.context_capsule_id : null,
      started_at: null,
      updated_at:
        typeof r.updated_at === "string" ? Date.parse(r.updated_at) || Date.now() : Date.now(),
      ttl_ms: null,
    };
  });

  return { nodes, boards, tasks };
}

export class SupabaseRealtimeClient {
  private ws: WebSocket | null = null;
  private hbTimer: number | null = null;
  private reconnectTimer: number | null = null;
  private closed = false;
  private seq = 1;
  private topic: string;

  constructor(
    private sess: StoredCloudSession,
    private handlers: CloudRealtimeHandlers,
  ) {
    this.topic = `realtime:lian:user:${sess.userId}`;
  }

  connect() {
    this.closed = false;
    const wsBase = this.sess.supabaseUrl
      .replace(/^https:\/\//, "wss://")
      .replace(/^http:\/\//, "ws://");
    const url = `${wsBase}/realtime/v1/websocket?apikey=${encodeURIComponent(this.sess.anonKey)}&vsn=1.0.0`;

    try {
      const socket = new WebSocket(url);
      this.ws = socket;

      socket.onopen = () => {
        if (this.closed || this.ws !== socket) return;
        this.send({
          topic: this.topic,
          event: "phx_join",
          payload: {
            config: {
              broadcast: { ack: false, self: false },
            },
            access_token: this.sess.accessToken,
          },
          ref: "1",
        });
        this.seq = 2;
        this.startHeartbeat();
      };

      socket.onmessage = (ev) => {
        if (this.closed || this.ws !== socket || typeof ev.data !== "string") return;
        try {
          const frame = JSON.parse(ev.data) as Record<string, unknown>;
          if (frame.event === "phx_reply" && frame.ref === "1") {
            const payload = (frame.payload ?? {}) as Record<string, unknown>;
            this.handlers.onConnected(payload.status === "ok");
            return;
          }
          if (frame.event !== "broadcast") return;
          const payload = (frame.payload ?? {}) as Record<string, unknown>;
          const innerEvent = payload.event;
          const data = payload.payload as Record<string, unknown> | undefined;
          if (!data) return;

          if (innerEvent === "task_upsert") {
            const artifacts = data.artifacts ?? data.artifacts_json;
            const decision = data.decision ?? data.decision_json;
            const telemetry = data.telemetry ?? data.telemetry_json;
            const task: TaskItem = {
              id: String(data.id ?? ""),
              node_id: String(data.node_id ?? ""),
              source_id: String(data.source_id ?? "cloud"),
              parent_id: typeof data.parent_id === "string" ? data.parent_id : null,
              space_id: typeof data.space_id === "string" ? data.space_id : null,
              kind: String(data.kind ?? "custom"),
              title: String(data.title ?? "Task"),
              status: String(data.status ?? "unknown") as TaskStatus,
              severity: String(data.severity ?? "info") as TaskSeverity,
              progress: null,
              tags: Array.isArray(data.tags) ? (data.tags as string[]) : [],
              badge: String(data.badge ?? ""),
              summary: String(data.summary ?? ""),
              metrics: Array.isArray(data.metrics) ? (data.metrics as MetricKv[]) : [],
              payload: { via: "supabase_realtime" },
              raw: null,
              actions: Array.isArray(data.actions) ? (data.actions as TaskAction[]) : [],
              artifacts: Array.isArray(artifacts) ? artifacts as ArtifactItem[] : undefined,
              decision: decision && typeof decision === "object" ? decision as DecisionPrompt : null,
              telemetry: telemetry && typeof telemetry === "object" ? telemetry as AgentTelemetry : null,
              context_capsule_id: typeof data.context_capsule_id === "string" ? data.context_capsule_id : null,
              started_at: null,
              updated_at:
                typeof data.updated_at === "number" ? data.updated_at : Date.now(),
              ttl_ms: null,
            };
            if (task.id) {
              this.handlers.onTaskUpsert(task);
            }
          } else if (innerEvent === "task_remove") {
            if (typeof data.id === "string") {
              this.handlers.onTaskRemove(data.id);
            }
          } else if (innerEvent === "board_updated") {
            if (typeof data.id === "string" && typeof data.name === "string") {
              this.handlers.onBoardUpdated?.({
                id: data.id,
                name: data.name,
                description: typeof data.description === "string" ? data.description : null,
                layout:
                  data.layout === "grid" || data.layout === "list" || data.layout === "hud"
                    ? data.layout
                    : "columns",
                widgets: Array.isArray(data.widgets)
                  ? (data.widgets as BoardConfig["widgets"])
                  : [],
              });
            }
          } else if (innerEvent === "action_result") {
            this.handlers.onActionResult({
              ok: Boolean(data.ok),
              task_id: String(data.task_id ?? ""),
              action_id: String(data.action_id ?? ""),
              message: String(data.message ?? ""),
            });
          }
        } catch {
          // ignore malformed frame
        }
      };

      socket.onclose = () => {
        if (this.ws !== socket) return;
        this.ws = null;
        this.handlers.onConnected(false);
        this.stopHeartbeat();
        if (!this.closed) {
          this.reconnectTimer = setTimeout(() => {
            this.reconnectTimer = null;
            this.connect();
          }, 3000);
        }
      };
    } catch {
      this.handlers.onConnected(false);
    }
  }

  broadcastAction(targetNodeId: string, taskId: string, actionId: string): boolean {
    return this.send({
      topic: this.topic,
      event: "broadcast",
      payload: {
        type: "broadcast",
        event: "invoke_action",
        payload: {
          target_node_id: targetNodeId,
          task_id: taskId,
          action_id: actionId,
        },
      },
      ref: String(this.seq++),
    });
  }

  broadcastBoardUpdate(board: BoardConfig) {
    this.send({
      topic: this.topic,
      event: "broadcast",
      payload: {
        type: "broadcast",
        event: "board_updated",
        payload: board,
      },
      ref: String(this.seq++),
    });
  }

  updateSession(sess: StoredCloudSession) {
    const tokenChanged = sess.accessToken !== this.sess.accessToken;
    this.sess = sess;
    if (tokenChanged) {
      this.send({
        topic: this.topic,
        event: "access_token",
        payload: { access_token: sess.accessToken },
        ref: String(this.seq++),
      });
    }
  }

  close() {
    this.closed = true;
    this.stopHeartbeat();
    if (this.reconnectTimer !== null) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    if (this.ws) {
      try {
        this.ws.close();
      } catch {
        // ignore
      }
      this.ws = null;
    }
    this.handlers.onConnected(false);
  }

  private startHeartbeat() {
    this.stopHeartbeat();
    this.hbTimer = setInterval(() => {
      this.send({
        topic: "phoenix",
        event: "heartbeat",
        payload: {},
        ref: String(this.seq++),
      });
    }, 25_000);
  }

  private stopHeartbeat() {
    if (this.hbTimer !== null) {
      clearInterval(this.hbTimer);
      this.hbTimer = null;
    }
  }

  private send(obj: unknown): boolean {
    if (this.ws && this.ws.readyState === WebSocket.OPEN) {
      this.ws.send(JSON.stringify(obj));
      return true;
    }
    return false;
  }
}

/** Durable action insert into `lian_action_requests` (complementing Realtime Broadcast). */
export async function queueDurableCloudAction(
  sess: StoredCloudSession,
  targetNodeId: string,
  taskId: string,
  actionId: string,
): Promise<boolean> {
  try {
    const resp = await fetch(`${sess.supabaseUrl}/rest/v1/lian_action_requests`, {
      method: "POST",
      headers: {
        apikey: sess.anonKey,
        Authorization: `Bearer ${sess.accessToken}`,
        "Content-Type": "application/json",
        Prefer: "return=minimal",
      },
      body: JSON.stringify({
        user_id: sess.userId,
        target_node_id: targetNodeId,
        task_id: taskId,
        action_id: actionId,
      }),
    });
    if (resp.status === 401 || resp.status === 403) throw new CloudAuthExpiredError();
    return resp.ok;
  } catch (error) {
    if (error instanceof CloudAuthExpiredError) throw error;
    return false;
  }
}

/** Persist Board view-level changes to Supabase Control Plane (`lian_boards`). */
export async function upsertCloudBoard(
  sess: StoredCloudSession,
  board: BoardConfig,
): Promise<boolean> {
  try {
    const resp = await fetch(
      `${sess.supabaseUrl}/rest/v1/lian_boards?on_conflict=user_id,board_id`,
      {
        method: "POST",
        headers: {
          apikey: sess.anonKey,
          Authorization: `Bearer ${sess.accessToken}`,
          "Content-Type": "application/json",
          Prefer: "resolution=merge-duplicates,return=minimal",
        },
        body: JSON.stringify([
          {
            user_id: sess.userId,
            board_id: board.id,
            name: board.name,
            description: board.description ?? null,
            layout: board.layout,
            widgets_json: board.widgets,
          },
        ]),
      },
    );
    return resp.ok;
  } catch {
    return false;
  }
}

/** Remove a dismissed task from Supabase `lian_task_snapshots`. */
export async function deleteCloudTask(
  sess: StoredCloudSession,
  nodeId: string,
  taskId: string,
): Promise<boolean> {
  try {
    const qs = `user_id=eq.${encodeURIComponent(sess.userId)}&node_id=eq.${encodeURIComponent(nodeId)}&task_id=eq.${encodeURIComponent(taskId)}`;
    const resp = await fetch(`${sess.supabaseUrl}/rest/v1/lian_task_snapshots?${qs}`, {
      method: "DELETE",
      headers: {
        apikey: sess.anonKey,
        Authorization: `Bearer ${sess.accessToken}`,
      },
    });
    return resp.ok;
  } catch {
    return false;
  }
}

/** Register this companion device in `lian_push_devices` for M4.3 waiting alerts. */
export async function registerCompanionDevice(
  sess: StoredCloudSession,
  devicePlatform: "ios" | "android" | "web",
  alertsEnabled: boolean,
): Promise<void> {
  try {
    const deviceId = await getOrCreateDeviceId();
    await fetch(
      `${sess.supabaseUrl}/rest/v1/lian_push_devices?on_conflict=user_id,device_id`,
      {
        method: "POST",
        headers: {
          apikey: sess.anonKey,
          Authorization: `Bearer ${sess.accessToken}`,
          "Content-Type": "application/json",
          Prefer: "resolution=merge-duplicates,return=minimal",
        },
        body: JSON.stringify([
          {
            user_id: sess.userId,
            device_id: deviceId,
            platform: devicePlatform,
            device_name: `lian-${devicePlatform}`,
            alerts_enabled: alertsEnabled,
            last_active_at: new Date().toISOString(),
          },
        ]),
      },
    );
  } catch {
    // Non-critical: table may not exist yet before migration is pushed
  }
}

const lastNotifiedByTask = new Map<string, number>();

/** Show OS/Mobile/Web notification when a remote agent enters `waiting_input` (30s cooldown). */
export async function notifyWaitingInputTask(
  task: TaskItem,
  hostname?: string | null,
): Promise<boolean> {
  const now = Date.now();
  const prev = lastNotifiedByTask.get(task.id) ?? 0;
  if (now - prev < 30_000) return false;
  lastNotifiedByTask.set(task.id, now);

  try {
    const perm = await Notifications.permission();
    if (perm !== "granted") return false;
    const hostPrefix = hostname ? `@${hostname} · ` : "";
    return await Notifications.show({
      id: `waiting:${task.id}`,
      title: `${task.title} needs input`,
      body: `${hostPrefix}${task.summary || task.badge || "Waiting for your approval"}`,
    });
  } catch {
    return false;
  }
}

export async function syncAppWaitingBadge(waitingCount: number): Promise<void> {
  try {
    await Notifications.setBadge(Math.max(0, Math.floor(waitingCount)));
  } catch {
    // Badge API unavailable on headless/TUI/some Linux DEs
  }
}
