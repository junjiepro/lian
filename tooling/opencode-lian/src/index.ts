import { spawn, type ChildProcess } from "node:child_process";
import path from "node:path";

type Fields = Record<string, unknown>;
type Session = {
  id: string;
  cwd: string;
  summary: string;
  parent?: string;
  status: string;
  pending: Set<string>;
  overflow: boolean;
  recent: string[];
};

const MAX_SESSIONS = 64;
const MAX_QUEUE = 32;
const MAX_CHILDREN = 2;
const MAX_PAYLOAD = 16 * 1024;
const MAX_PENDING = 16;
const CHILD_TIMEOUT = 1000;
const record = (value: unknown): Fields | undefined =>
  value !== null && typeof value === "object" && !Array.isArray(value)
    ? value as Fields : undefined;
const text = (value: unknown, bytes: number): string | undefined =>
  typeof value === "string" && value.length > 0 && Buffer.byteLength(value) <= bytes
    && !/[\x00-\x1f\x7f]/.test(value) ? value : undefined;

function title(value: unknown): string {
  const result = text(value, 960)?.slice(0, 240);
  // Titles are metadata, never a route for forwarding credential-shaped content.
  return result && !/(?:\b(?:sk[-_]|gh[pousr]_|github_pat_|AKIA|ASIA)|(?:api[_-]?key|authorization|password|secret|token)\s*[:=])/i.test(result)
    ? result : "OpenCode session";
}

async function server(input: { directory: string }, options: Fields = {}) {
  const directory = text(input?.directory, 4096);
  const requestedBin = text(options.lian_bin, 2048);
  const executable = requestedBin ?? "lian";
  const requestedData = text(options.data_dir, 2048);
  const valid = directory && path.isAbsolute(directory)
    && (!requestedBin || (path.isAbsolute(requestedBin)
      && ["lian", "lian.exe"].includes(path.basename(requestedBin))))
    && (options.lian_bin === undefined || requestedBin)
    && (options.data_dir === undefined || (requestedData && path.isAbsolute(requestedData)));
  const env: NodeJS.ProcessEnv = {};
  for (const key of [
    "PATH", "Path", "PATHEXT", "SYSTEMROOT", "SystemRoot", "WINDIR", "windir",
    "HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP", "TMPDIR",
    "XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME", "LIAN_DATA_DIR", "LANG", "LC_ALL",
  ]) {
    if (process.env[key] !== undefined) env[key] = process.env[key];
  }
  if (requestedData) env.LIAN_DATA_DIR = requestedData;
  const sessions = new Map<string, Session>();
  const queue = new Map<string, string>();
  const active = new Map<string, { child: ChildProcess; done: Promise<void> }>();
  let disposed = !valid;

  function pump() {
    while (!disposed && active.size < MAX_CHILDREN) {
      const next = [...queue].find(([id]) => !active.has(id));
      if (!next) return;
      const [id, body] = next;
      queue.delete(id);
      let child: ChildProcess;
      try {
        child = spawn(executable, ["hook", "opencode"], {
          cwd: directory, env, shell: false, windowsHide: true,
          stdio: ["pipe", "ignore", "ignore"],
        });
      } catch {
        continue;
      }
      let resolve!: () => void;
      const done = new Promise<void>((finish) => { resolve = finish; });
      let finished = false;
      let escalation: ReturnType<typeof setTimeout> | undefined;
      const stop = () => {
        if (child.exitCode === null && child.signalCode === null) {
          child.kill();
          escalation = setTimeout(() => {
            if (child.exitCode === null && child.signalCode === null) child.kill("SIGKILL");
          }, 250);
          escalation.unref();
        }
      };
      const timeout = setTimeout(stop, CHILD_TIMEOUT);
      timeout.unref();
      active.set(id, { child, done });
      const finish = () => {
        if (finished) return;
        finished = true;
        clearTimeout(timeout);
        if (escalation) clearTimeout(escalation);
        active.delete(id);
        resolve();
        pump();
      };
      child.once("error", finish);
      child.once("close", finish);
      child.stdin?.on("error", () => {});
      child.stdin?.end(body);
    }
  }

  function enqueue(session: Session, event: string) {
    const body = JSON.stringify({
      session_id: session.id, cwd: session.cwd, summary: session.summary,
      parent_id: session.parent, hook_event_name: event,
      status: session.pending.size || session.overflow ? "waiting_input" : session.status,
    });
    if (Buffer.byteLength(body) > MAX_PAYLOAD) return;
    if (!queue.has(session.id) && queue.size >= MAX_QUEUE) queue.delete(queue.keys().next().value!);
    queue.set(session.id, body);
    pump();
  }

  return {
    async event(input: unknown) {
      if (disposed) return;
      try {
        const event = record(record(input)?.event);
        const kind = text(event?.type, 64);
        if (!kind || ![
          "session.created", "session.updated", "session.deleted", "session.status",
          "session.idle", "session.error", "permission.asked", "permission.updated", "permission.replied",
        ].includes(kind)) return;
        const props = record(event?.properties);
        const info = record(props?.info);
        const id = text(props?.sessionID ?? info?.id, 192);
        if (!id) return;
        const sourceId = text(event?.id, 192);
        let session = sessions.get(id);
        if (sourceId && session?.recent.includes(sourceId)) return;
        if (!session) {
          if (sessions.size >= MAX_SESSIONS) {
            const unblocked = [...sessions].find(([, entry]) => !entry.pending.size && !entry.overflow);
            if (!unblocked) return;
            sessions.delete(unblocked[0]);
          }
          session = {
            id, cwd: directory!, summary: "OpenCode session", status: "idle",
            pending: new Set(), overflow: false, recent: [],
          };
        }
        if (sourceId) session.recent = [...session.recent, sourceId].slice(-8);
        if (info) {
          const cwd = text(info.directory, 4096);
          if (cwd && path.isAbsolute(cwd)) session.cwd = cwd;
          session.summary = title(info.title);
          session.parent = text(info.parentID, 192);
        }
        sessions.delete(id);
        sessions.set(id, session);
        let normalized = kind;
        if (kind === "session.status") {
          const state = text(record(props?.status)?.type, 32);
          if (!["busy", "retry", "idle"].includes(state ?? "")) return;
          session.status = state === "idle" ? "idle" : "running";
          normalized = state === "idle" ? "session.idle" : "session.busy";
          if (state === "idle") { session.pending.clear(); session.overflow = false; }
        } else if (kind === "session.idle") {
          session.status = "idle";
          session.pending.clear();
          session.overflow = false;
        } else if (kind === "session.error") {
          session.status = "failed";
          session.pending.clear();
          session.overflow = false;
        } else if (kind === "permission.asked" || kind === "permission.updated") {
          const request = text(props?.id, 192);
          if (!request) return;
          if (session.pending.size < MAX_PENDING || session.pending.has(request)) session.pending.add(request);
          else session.overflow = true;
          normalized = "PermissionRequest";
        } else if (kind === "permission.replied") {
          const request = text(props?.requestID ?? props?.permissionID, 192);
          if (!request) return;
          session.pending.delete(request);
        }
        enqueue(session, normalized);
        if (kind === "session.deleted") sessions.delete(id);
      } catch {
        // Observation is fail-open: malformed events or an offline CLI never block the host.
      }
    },
    async dispose() {
      disposed = true;
      queue.clear();
      sessions.clear();
      const children = [...active.values()];
      for (const { child } of children) {
        if (child.exitCode === null && child.signalCode === null) child.kill();
      }
      await Promise.all(children.map(({ done }) => done));
    },
  };
}

// OpenCode 1.19.5's V1 loader accepts this id/server module; no SDK runtime import.
export default { id: "opencode-lian", server };
