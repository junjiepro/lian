export type TaskStatus =
  | "running"
  | "waiting_input"
  | "idle"
  | "succeeded"
  | "failed"
  | "unknown";

export type TaskSeverity = "info" | "attention" | "warning" | "critical";

export type ViewLevel = "hidden" | "badge" | "compact" | "detail";

export type WsTier = "badge" | "compact" | "detail";

export type ActivePanel = "none" | "inspector" | "sources" | "nodes" | "cloud" | "settings";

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

export type ArtifactKind =
  | "preview_url"
  | "screenshot"
  | "diff_summary"
  | "report_md"
  | "pull_request"
  | "file"
  | "metric_snapshot";

export interface ArtifactItem {
  id: string;
  task_id: string;
  space_id?: string | null;
  kind: ArtifactKind;
  title: string;
  summary: string;
  uri?: string | null;
  preview?: Record<string, unknown> | null;
  context_capsule_id?: string | null;
  actions?: TaskAction[];
  archived?: boolean;
  inferred?: boolean;
  created_at: number;
}

export interface DecisionOption {
  id: string;
  label: string;
  primary?: boolean;
  danger?: boolean;
}

export interface DecisionPrompt {
  id: string;
  question: string;
  evidence: string;
  evidence_image?: string | null;
  options: DecisionOption[];
  blocking_count?: number;
  created_at: number;
}

export interface TerminalHint {
  pid?: number | null;
  app?: string | null;
  tmux_pane?: string | null;
  zellij_session?: string | null;
  window_id?: string | null;
  cwd?: string | null;
  tty?: string | null;
  wt_session?: string | null;
  iterm_session_id?: string | null;
  wezterm_pane?: string | null;
  kitty_window_id?: string | null;
  wsl_distro?: string | null;
}

export interface AgentTelemetry {
  model?: string | null;
  context_used_tokens?: number | null;
  context_max_tokens?: number | null;
  tool_catalog_tokens?: number | null;
  tool_count?: number | null;
  cost_usd?: number | null;
  cache_hit_ratio?: number | null;
  current_tool?: string | null;
  cwd?: string | null;
  git_branch?: string | null;
  terminal_hint?: TerminalHint | null;
}

export interface PublishArtifactRequest {
  id?: string;
  task_id: string;
  space_id?: string | null;
  kind: ArtifactKind;
  title: string;
  summary?: string;
  uri?: string | null;
  preview?: Record<string, unknown> | null;
  context_capsule_id?: string | null;
  actions?: TaskAction[];
}

export interface ArchiveArtifactResult {
  ok: boolean;
  id: string;
  archived: boolean;
}

export interface TaskRawResponse {
  id: string;
  raw: string | null;
  payload: Record<string, unknown>;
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
  space_id?: string | null;
  artifacts?: ArtifactItem[];
  decision?: DecisionPrompt | null;
  telemetry?: AgentTelemetry | null;
  context_capsule_id?: string | null;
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
  kind: "declarative_cli" | "stdio_rpc";
  enabled: boolean;
  running: boolean;
  description?: string | null;
  command: string[];
  path?: string | null;
  last_error?: string | null;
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

export interface OnboardingTool {
  id: string;
  name: string;
  detected: boolean;
  hooks_configured: boolean;
  can_configure_hooks: boolean;
}

export interface OnboardingStatus {
  completed: boolean;
  tools: OnboardingTool[];
}

export interface OnboardingApplyRequest {
  configure_hooks: string[];
  dismiss_only?: boolean;
}

export interface OnboardingApplyResult {
  ok: boolean;
  completed: boolean;
  configured: string[];
  errors: string[];
}

export interface ActionResult {
  ok: boolean;
  task_id: string;
  action_id: string;
  message: string;
  /** UI-only: relay acceptance is not execution completion. */
  queued?: boolean;
  /** UI-only: avoid duplicating a toast already emitted by the transport. */
  toast_shown?: boolean;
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

export type SpaceAttentionMode = "outcome_first" | "decisions_only" | "live_telemetry";
export type SpaceLayoutPreset = "artifact_gallery" | "decision_desk" | "bento" | "compare_branches";

export interface SpaceAttention {
  mode: SpaceAttentionMode;
  quiet_while_running: boolean;
  notify_on: string[];
}

export interface SpacePermissions {
  observe: string[];
  git_read: boolean;
  notify: boolean;
  network: string[];
  exec: string[][];
}

export interface SpaceSource {
  id: string;
  kind: string;
  source_ids: string[];
  kinds: string[];
  tags: string[];
  command: string[];
  cwd?: string | null;
  interval_ms?: number | null;
  parser?: string | null;
}

export interface SpaceExtractor {
  on_status: TaskStatus[];
  artifact_kind: ArtifactKind;
  title_template: string;
  summary_template?: string | null;
}

export interface SpaceAction {
  id: string;
  label: string;
  kind: string;
  target_agent?: string | null;
  prompt?: string | null;
  command: string[];
  url?: string | null;
}

export interface SpaceLayout { preset: SpaceLayoutPreset; }

export interface SpaceManifest {
  schema: string;
  id: string;
  name: string;
  tagline: string;
  version: string;
  icon: string;
  accent: string;
  author: string;
  category: string;
  remixed_from?: string | null;
  attention: SpaceAttention;
  permissions: SpacePermissions;
  sources: SpaceSource[];
  extractors: SpaceExtractor[];
  actions: SpaceAction[];
  layout: SpaceLayout;
}

export interface RemixPromptEntry {
  prompt: string;
  agent?: string | null;
  created_at: number;
}

export interface RemixLineage {
  origin_repo?: string | null;
  origin_sha?: string | null;
  remixed_from?: string | null;
  agent?: string | null;
  prompt_history: RemixPromptEntry[];
  created_at: number;
  updated_at: number;
}

export interface SpaceRecord {
  manifest: SpaceManifest;
  path?: string | null;
  builtin: boolean;
  exec_approved: boolean;
  approved_exec: string[][];
  pending_exec: string[][];
  lineage?: RemixLineage | null;
  last_error?: string | null;
  updated_at: number;
}

export interface ExploreSpaceEntry {
  id: string;
  name: string;
  tagline: string;
  category: string;
  author: string;
  repo: string;
  sha256: string;
  preview_image?: string | null;
  permissions_summary: string;
  requires_exec: boolean;
  tools: string[];
  remix_count: number;
  tags: string[];
  builtin: boolean;
  installed?: boolean;
}

export interface SpaceValidationReport {
  valid: boolean;
  errors: string[];
  warnings: string[];
  requested_exec: string[][];
  new_exec: string[][];
}

export interface AiRemixStage {
  step: string;
  status: string;
  detail?: string | null;
}

export interface AiRemixResponse {
  ok: boolean;
  space?: SpaceRecord | null;
  stages: AiRemixStage[];
  validation: SpaceValidationReport;
  requires_permission_approval: boolean;
  pending_exec: string[][];
  error?: string | null;
  draft_id?: string | null;
  draft_diff?: string | null;
  job_id?: string | null;
  rollback_available?: boolean;
}

export interface ContextEnv {
  repo_root?: string | null;
  git_branch?: string | null;
  git_head?: string | null;
  active_urls?: string[];
}

export interface ContextCapsule {
  schema: string;
  id: string;
  space_id?: string | null;
  origin_agent: string;
  origin_task_id: string;
  goal: string;
  verified_facts: string[];
  decisions: string[];
  changed_files: string[];
  artifact_ids: string[];
  open_questions: string[];
  constraints?: string[];
  rejected_paths?: string[];
  test_verdicts?: string[];
  diff_hunks?: string[];
  env: ContextEnv;
  created_at: number;
}

export type ReceiptFormat = "markdown" | "pr" | "json";

export interface CreateReceiptRequest {
  task_id?: string | null;
  capsule_id?: string | null;
  format?: ReceiptFormat;
  include_diff?: boolean;
  anonymize_paths?: boolean;
}

export interface ReceiptResult {
  capsule_id: string;
  task_id: string;
  format?: ReceiptFormat;
  content: string;
  redactions_applied?: number;
  redaction_categories?: string[];
  created_at: number;
}

export interface SpaceMemoryNote {
  id: string;
  space_id: string;
  kind: string;
  content: string;
  source_agent?: string | null;
  task_id?: string | null;
  created_at: number;
}

export interface FileClaim {
  id: string;
  space_id: string;
  agent: string;
  task_id?: string | null;
  files: string[];
  note?: string | null;
  claimed_at: number;
  expires_at: number;
}

export interface HandoffResult {
  ok: boolean;
  capsule?: ContextCapsule;
  capsule_id?: string;
  target_agent?: string;
  target?: string;
  handoff_file?: string;
  markdown_path?: string;
  markdown?: string;
  command: string[] | string;
  command_display?: string;
  launched: boolean;
  exit_code?: number | null;
  output_excerpt?: string | null;
  message: string;
}

export interface SpaceContextSnapshot {
  space_id: string;
  notes: SpaceMemoryNote[];
  capsules: ContextCapsule[];
  file_claims: FileClaim[];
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
      spaces?: SpaceRecord[];
      peers?: PeerConfig[];
      cloud?: CloudStatus;
    }
  | { type: "task_upsert"; task: TaskItem }
  | { type: "task_remove"; id: string }
  | { type: "board_updated"; board: BoardConfig }
  | { type: "space_updated"; space: SpaceRecord }
  | { type: "space_removed"; id: string }
  | { type: "capsule_created"; capsule: ContextCapsule }
  | { type: "source_updated"; source: SourceConfig }
  | { type: "plugins_updated"; plugins: PluginInfo[] }
  | { type: "nodes_updated"; nodes: NodeInfo[]; peers: PeerConfig[] }
  | { type: "cloud_updated"; cloud: CloudStatus }
  | { type: "action_result"; result: ActionResult }
  | { type: "pong"; ts: number };
