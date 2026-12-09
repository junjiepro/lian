export type TaskStatus =
  | "running"
  | "waiting_input"
  | "idle"
  | "succeeded"
  | "failed"
  | "unknown";

export type TaskSeverity = "info" | "attention" | "warning" | "critical";

export type ViewLevel = "hidden" | "badge" | "compact" | "detail";

export type BoardLayout = "grid" | "columns" | "list" | "hud";

export type PeerPermission = "read" | "action" | "admin";

export type PeerTransport = "direct" | "ssh_tunnel";

export interface MetricKv {
  label: string;
  value: string;
  unit?: string;
  tone?: string;
}

export interface TaskAction {
  id: string;
  label: string;
  kind: string;
  danger: boolean;
}

export interface TaskItem {
  id: string;
  node_id: string;
  source_id: string;
  parent_id?: string | null;
  kind: string;
  title: string;
  status: TaskStatus;
  severity: TaskSeverity;
  progress?: number | null;
  tags: string[];
  badge: string;
  summary: string;
  metrics: MetricKv[];
  payload: Record<string, unknown>;
  raw?: string | null;
  actions: TaskAction[];
  started_at?: number | null;
  updated_at: number;
  ttl_ms?: number | null;
}

export interface TaskSelector {
  node_ids: string[];
  source_ids: string[];
  kinds: string[];
  statuses: TaskStatus[];
  tags: string[];
}

export interface WidgetBinding {
  id: string;
  title_override?: string | null;
  selector: TaskSelector;
  view_level: ViewLevel;
  renderer: string;
  col_span: number;
  sort_order: number;
}

export interface BoardConfig {
  id: string;
  name: string;
  description?: string | null;
  layout: BoardLayout;
  widgets: WidgetBinding[];
}

export interface SourceConfig {
  id: string;
  name: string;
  kind:
    | "cli"
    | "builtin_sysinfo"
    | "claude_code"
    | "codex"
    | "orca"
    | "stdio_rpc";
  enabled: boolean;
  interval_ms: number;
  timeout_ms: number;
  command: string[];
  command_windows?: string[] | null;
  mode: "poll" | "stream";
  parser: "auto" | "json" | "docker_info" | "lines" | "raw";
  cwd?: string | null;
  tags: string[];
}

export interface PluginInfo {
  id: string;
  name: string;
  version: string;
  kind: "cli" | "stdio_rpc";
  description?: string | null;
  enabled: boolean;
  running: boolean;
  manifest_path: string;
  tags: string[];
}

export interface NodeInfo {
  node_id: string;
  hostname: string;
  os: string;
  arch: string;
  version: string;
  online: boolean;
  is_local?: boolean;
  public_key?: string | null;
  address?: string | null;
  permission?: PeerPermission;
}

export interface PeerConfig {
  id: string;
  name: string;
  address: string;
  transport: PeerTransport;
  ssh_target?: string | null;
  ssh_remote_port?: number | null;
  public_key?: string | null;
  pair_code?: string | null;
  permission: PeerPermission;
  enabled: boolean;
}

export interface PairInfo {
  node_id: string;
  hostname: string;
  public_key: string;
  pair_code: string;
  listen_addr: string;
  pair_uri: string;
}

export interface ActionResult {
  ok: boolean;
  task_id: string;
  action_id: string;
  message: string;
}

export interface CloudStatus {
  enabled: boolean;
  authenticated: boolean;
  realtime_connected: boolean;
  supabase_url: string;
  cloud_web_url?: string | null;
  user_id?: string | null;
  email?: string | null;
  last_sync_at?: number | null;
  last_error?: string | null;
  cloud_node_count: number;
  include_raw: boolean;
}

export type WsServerFrame =
  | {
      type: "snapshot";
      node: NodeInfo;
      nodes?: NodeInfo[];
      tasks: TaskItem[];
      boards: BoardConfig[];
      sources: SourceConfig[];
      plugins?: PluginInfo[];
      peers?: PeerConfig[];
      cloud?: CloudStatus;
    }
  | { type: "task_upsert"; task: TaskItem }
  | { type: "task_remove"; id: string }
  | { type: "board_updated"; board: BoardConfig }
  | { type: "source_updated"; source: SourceConfig }
  | { type: "plugins_updated"; plugins: PluginInfo[] }
  | { type: "nodes_updated"; nodes: NodeInfo[]; peers: PeerConfig[] }
  | { type: "cloud_updated"; cloud: CloudStatus }
  | { type: "action_result"; result: ActionResult }
  | { type: "pong"; ts: number };
