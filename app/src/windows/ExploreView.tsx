import { cleanup, computed, effect, keymap, List, resource, Scroll, signal, Text, untracked, View, windowSize } from "nsh";
import { t, type TranslationKey } from "nsh/i18n";
import {
  aiRemixSpace, approveSpacePermissions, cancelAiRemix, exploreCatalog, exploreLoading,
  fetchAvailableRemixAgents, fetchExploreCatalog, remixSpace, rollbackSpace,
} from "../store/daemon";
import type { AiRemixResponse, ExploreSpaceEntry, SpaceRecord } from "../store/types";
import { AlertDialog, Button, Dialog, EmptyState, EvidenceWell, Icon, ProofCard, SearchField, Select, Tab, Tabs, TextField, ToolIcon, pushToast } from "../ui";

function categoryLabel(category: string): string {
  switch (category) {
    case "all": return t("explore.all");
    case "coding": return t("explore.coding");
    case "ship": return t("explore.ship");
    case "research": return t("explore.research");
    case "ops": return t("explore.ops");
    case "personal": return t("explore.personal");
    default: return category;
  }
}

/** Community metadata stays verbatim; unknown starter IDs have the same fallback. */
function catalogLabel(entry: ExploreSpaceEntry, field: "name" | "tagline" | "permissions"): string {
  const fallback = field === "permissions" ? entry.permissions_summary : entry[field];
  if (!entry.builtin) return fallback;
  const key = `explore.catalog.${entry.id}.${field}`;
  const localized = t(key as TranslationKey);
  return localized.endsWith(`.${key}`) ? fallback : localized;
}

function stageStatus(status?: string): string | undefined {
  if (status === "done") return t("explore.stage_done");
  if (status === "failed") return t("explore.stage_failed");
  if (status === "pending" || status === "running") return t("explore.pending");
  if (status === "awaiting_approval" || status === "needs_approval") return t("explore.permissions_awaiting");
  return status;
}

export function CapabilityShield(props: { pending?: boolean; approved?: boolean }) {
  return <View class="flex-row items-center gap-1" accessibilityLabel={t("capability.shield")}>
    <Icon name="shield" size="sm" tone={props.pending ? "status-waiting" : "status-ok"} />
    <Text class={`text-xs ${props.pending ? "text-status-waiting" : "text-muted-foreground"}`}>
      {t(props.pending ? "capability.exec_required" : props.approved ? "capability.exec_approved" : "capability.read_only")}
    </Text>
  </View>;
}

/** Keep argv boundaries visible; never render a shell command as an execution grant. */
function permissionDescription(commands: string[][]) {
  return `${t("explore.exec_explanation")}\n\n${t("capability.review_argv")}\n\n${commands.map((argv) => JSON.stringify(argv)).join("\n")}`;
}
export async function reviewSpacePermissions(space: SpaceRecord): Promise<void> {
  try {
    const result = await AlertDialog.show({ title: t("capability.grant_title"), description: permissionDescription(space.pending_exec),
      actions: [{ id: "cancel", label: t("common.cancel"), role: "cancel" }, { id: "approve", label: t("space.approve_exec") }] });
    if (result.action !== "approve") return;
    await approveSpacePermissions(space.manifest.id, { exec: space.pending_exec, approve_all: false });
    pushToast({ message: t("capability.exec_approved"), description: space.manifest.name, kind: "success" });
  } catch (error) { pushToast({ message: t("space.approve_exec"), description: String(error), kind: "error" }); }
}

function agentLabel(agent: string): string {
  return agent === "claude" || agent === "claude-code" ? "Claude Code" : agent === "codex" ? "Codex" : agent === "opencode" ? "OpenCode" : agent;
}

interface AiRemixDialogProps {
  spaceId: string;
  name: string;
  cloneFirst?: boolean;
  onClose: () => void;
  onOpenSpace: (id: string) => void;
}
/** Preview creates one draft; Apply commits that draft, never a second agent run. */
export function AiRemixDialog(props: AiRemixDialogProps) {
  const prompt = signal("");
  const agent = signal("auto");
  const operation = signal<"preview" | "commit" | "template" | null>(null);
  const response = signal<AiRemixResponse | null>(null);
  const error = signal<string | null>(null);
  const agents = resource(fetchAvailableRemixAgents);
  const agentItems = computed(() => [{ value: "auto", title: t("explore.auto") },
    ...(agents() ?? []).map((id) => ({ value: id, title: agentLabel(id) }))]);
  const newSlug = props.cloneFirst ? `${props.spaceId}-remix-${crypto.randomUUID().slice(0, 8)}` : undefined;
  let submitted: { prompt: string; agent?: string; new_slug?: string } | null = null;
  let jobId: string | null = null;
  let revision = 0;
  let alive = true;
  let closed = false;
  const busy = () => operation() !== null;
  const draft = () => response()?.draft_id ? response() : null;
  const cancelJob = () => {
    const id = jobId;
    jobId = null;
    if (id) void cancelAiRemix(id).catch((cause) => pushToast({ message: t("explore.cancel_job"), description: String(cause), kind: "error" }));
  };
  const close = () => {
    // Applying an exact draft is an atomic commit, not a cancellable agent process.
    if (closed || operation() === "commit" || operation() === "template") return;
    closed = true;
    revision += 1;
    cancelJob();
    props.onClose();
  };
  cleanup(() => { alive = false; revision += 1; cancelJob(); });
  // Own Escape while mounted; a focused Select takes it first for its own popup.
  keymap.bind("escape", close, { when: "always" });
  const steps = ["stage", "edit", "validate", "permissions", "swap"];
  const stepLabel = (step: string) => t(step === "stage" ? "explore.stage" : step === "edit" ? "explore.edit"
    : step === "validate" ? "explore.validate" : step === "permissions" ? "explore.permissions_stage" : "explore.reload");
  const submit = async () => {
    if (busy() || draft() || !prompt().trim() || !agents()?.length) return;
    const request = ++revision;
    submitted = { prompt: prompt().trim(), agent: agent() === "auto" ? undefined : agent(), new_slug: newSlug };
    jobId = crypto.randomUUID();
    operation.set("preview"); error.set(null); response.set(null);
    try {
      const result = await aiRemixSpace(props.spaceId, submitted.prompt, {
        agent: submitted.agent, new_slug: submitted.new_slug, preview_only: true, job_id: jobId,
      });
      if (!alive || closed || request !== revision) return;
      response.set(result);
      if (!result.draft_id || !result.validation.valid) {
        error.set(result.error || result.validation.errors.join("\n") || t("explore.ai_failed"));
      }
    } catch (cause) { if (alive && !closed && request === revision) error.set(String(cause)); }
    finally { if (alive && !closed && request === revision) operation.set(null); }
  };
  const apply = async () => {
    const reviewed = draft();
    if (busy() || !reviewed?.draft_id || !reviewed.validation.valid || !submitted) return;
    const request = ++revision;
    operation.set("commit"); error.set(null);
    try {
      const result = await aiRemixSpace(props.spaceId, submitted.prompt, {
        commit_draft_id: reviewed.draft_id,
        approve_new_permissions: reviewed.pending_exec.length > 0,
        approved_exec: reviewed.pending_exec,
      });
      if (!alive || closed || request !== revision) return;
      if (!result.ok || !result.space || result.requires_permission_approval || result.pending_exec.length > 0) {
        // Retain the reviewed draft for a recoverable commit failure.
        error.set(result.error || result.validation.errors.join("\n") || t("explore.ai_failed"));
        return;
      }
      jobId = null;
      const space = result.space;
      pushToast({ message: t("explore.ai_complete"), description: space.manifest.name, kind: "success",
        action: result.rollback_available ? { label: t("explore.rollback"), onPress: () => {
          void rollbackSpace(space.manifest.id).then(() => pushToast({ message: t("explore.rolled_back"), kind: "success" }))
            .catch((cause) => pushToast({ message: t("explore.rollback"), description: String(cause), kind: "error" }));
        } } : undefined });
      closed = true;
      props.onOpenSpace(space.manifest.id);
      props.onClose();
    } catch (cause) { if (alive && !closed && request === revision) error.set(String(cause)); }
    finally { if (alive && !closed && request === revision) operation.set(null); }
  };
  const createTemplate = async () => {
    if (busy()) return;
    const request = ++revision;
    operation.set("template"); error.set(null);
    try {
      const space = await remixSpace(props.spaceId, { approve_permissions: false });
      if (!alive || closed || request !== revision) return;
      cancelJob();
      pushToast({ message: t("explore.remixed"), description: space.manifest.name, kind: "success" });
      closed = true;
      props.onOpenSpace(space.manifest.id); props.onClose();
    } catch (cause) { if (alive && !closed && request === revision) error.set(String(cause)); }
    finally { if (alive && !closed && request === revision) operation.set(null); }
  };
  return <Dialog open title={t("explore.ai_remix")} description={props.name} testID="ai-remix-dialog" class="w-full max-w-2xl"
    closeOnEscape={!busy()} closeOnBackdropPress={!busy()} closeOnSwipe={!busy()} onCancel={close}
    onClose={close} onOpenChange={({ open }) => { if (!open) close(); }}
    footer={<><Button label={t(operation() === "preview" ? "explore.cancel_job" : draft() ? "explore.close_continues" : "common.cancel")}
      variant="ghost" size="sm" disabled={operation() === "commit" || operation() === "template"} onPress={close} />
      <If when={draft()} else={<Button label={t("explore.ai_run")} size="sm" loading={operation() === "preview"}
        disabled={busy() || !prompt().trim() || !agents()?.length} onPress={() => void submit()} />}>
        <Button label={t(response()!.pending_exec.length > 0 ? "explore.apply_and_approve" : "explore.apply_draft")}
          size="sm" loading={operation() === "commit"} disabled={busy() || !response()?.validation.valid} onPress={() => void apply()} />
      </If></>}>
    <Scroll style={{ maxHeight: Math.max(160, windowSize().height - 220) }} contentClass="gap-3">
      <If when={props.cloneFirst}><Text class="text-sm text-muted-foreground">{t("explore.ai_clone_hint")}</Text></If>
      <If when={agents.state() === "pending"} else={<If when={agents()?.length} else={<View class="gap-2">
        <Text role="alert" class="text-sm text-foreground-secondary">{t("explore.no_local_agents")}</Text>
        <Button label={t("explore.create_from_template")} icon="copy" size="sm" variant="outline" loading={operation() === "template"}
          disabled={busy()} onPress={() => void createTemplate()} />
      </View>}><Text class="text-xs text-muted-foreground">{t("explore.available_agents", { agents: (agents() ?? []).map(agentLabel).join(", ") })}</Text></If>}>
        <Text class="text-xs text-muted-foreground">{t("common.loading")}</Text>
      </If>
      <Text class="text-sm text-foreground-secondary">{t("explore.agent_permission_notice")}</Text>
      <TextField label={t("explore.prompt_label")} placeholder={t("explore.remix_prompt")} value={prompt()} onChange={prompt.set}
        disabled={busy() || Boolean(draft())} onSubmit={() => void submit()} />
      <Select accessibilityLabel={t("explore.agent")} value={agent()} onChange={(value) => agent.set(value ?? "auto")}
        disabled={busy() || Boolean(draft()) || !agents()?.length} items={agentItems()} />
      <View class="flex-row flex-wrap gap-2 border-t border-border pt-3" accessibilityLabel={t("explore.stages")}>
        <Each of={steps}>{(step) => <View class="flex-row items-center gap-1.5">
          <Icon name={response()?.stages.find((stage) => stage.step === step())?.status === "done" ? "check" : response()?.stages.find((stage) => stage.step === step())?.status === "failed" ? "alert-triangle" : "more-horizontal"} size="sm" tone="muted-foreground" />
          <Text class="text-xs text-foreground-secondary">{stepLabel(step())}</Text>
          <Text class="text-xs text-muted-foreground">{step() === "permissions" && draft() && response()!.pending_exec.length > 0
            ? t("explore.permissions_awaiting") : stageStatus(response()?.stages.find((stage) => stage.step === step())?.status) ?? t(busy() ? "explore.pending" : "explore.not_started")}</Text>
        </View>}</Each>
      </View>
      <If when={draft()}>{(result) => <View class="gap-2" testID="ai-remix-draft">
        <Text role="header" class="text-base font-semibold text-foreground">{t("explore.draft_ready")}</Text>
        <Text class="text-sm text-foreground-secondary">{t("explore.draft_diff_title")}</Text>
        <EvidenceWell><Scroll class="max-h-64" contentClass="gap-2"><Text class="font-mono text-xs text-foreground-secondary select-text">{result().draft_diff || t("palette.no_evidence")}</Text></Scroll></EvidenceWell>
        <If when={result().pending_exec.length > 0}><Text role="header" class="text-sm font-medium text-foreground">{t("capability.diff")}</Text>
          <EvidenceWell><Text class="font-mono text-xs text-foreground-secondary select-text">{permissionDescription(result().pending_exec)}</Text></EvidenceWell>
        </If>
      </View>}</If>
      <If when={response()}>{(result) => <View class="gap-1">
        <Each of={result().stages.filter((stage) => stage.detail)}>{(stage) => <Text class="text-xs text-muted-foreground">{stage().detail}</Text>}</Each>
        <Each of={result().validation.warnings}>{(warning) => <Text class="text-xs text-status-waiting">{warning()}</Text>}</Each>
      </View>}</If>
      <If when={error()}><Text role="alert" class="text-sm text-status-failed">{error()}</Text></If>
    </Scroll>
  </Dialog>;
}

export interface ExploreViewProps { onOpenSpace: (id: string) => void; wide?: boolean; }
export function ExploreView(props: ExploreViewProps) {
  const query = signal("");
  const category = signal("all");
  const error = signal<string | null>(null);
  const pendingId = signal<string | null>(null);
  const aiSource = signal<ExploreSpaceEntry | null>(null);
  let revision = 0;
  let alive = true;
  cleanup(() => { alive = false; revision += 1; });
  const load = async (cat: string) => {
    const request = ++revision;
    error.set(null);
    // Server-side English-only q filtering would discard Chinese matches before localization.
    try { await fetchExploreCatalog(undefined, cat); }
    catch (cause) { if (alive && request === revision) error.set(String(cause)); }
  };
  effect(() => { const cat = category(); untracked(() => void load(cat)); });
  const entries = computed(() => {
    const terms = query().toLowerCase().trim().split(/\s+/).filter(Boolean);
    return exploreCatalog().filter((entry) => (category() === "all" || entry.category === category())
      && terms.every((term) => `${catalogLabel(entry, "name")} ${catalogLabel(entry, "tagline")} ${catalogLabel(entry, "permissions")} ${entry.name} ${entry.tagline} ${entry.tools.join(" ")} ${entry.tags.join(" ")}`.toLowerCase().includes(term)));
  });
  const remix = async (entry: ExploreSpaceEntry) => {
    if (pendingId() || entry.installed === false) return;
    pendingId.set(entry.id);
    try {
      let approve = false;
      if (entry.requires_exec) {
        const result = await AlertDialog.show({ title: t("capability.grant_title"), description: `${catalogLabel(entry, "permissions")}\n\n${t("explore.exec_explanation")}`,
          actions: [{ id: "cancel", label: t("common.cancel"), role: "cancel" },
            { id: "readonly", label: t("explore.remix_read_only") }, { id: "approve", label: t("explore.remix_approve") }] });
        if (!alive || !result.action || result.action === "cancel") return;
        approve = result.action === "approve";
      }
      // Clone without grants. Consent applies to the returned argv, never a catalog summary.
      const space = await remixSpace(entry.id, { approve_permissions: false });
      if (approve && alive && space.pending_exec.length > 0) await reviewSpacePermissions(space);
      if (!alive) return;
      pushToast({ message: t("explore.remixed"), description: space.manifest.name, kind: "success" });
      props.onOpenSpace(space.manifest.id);
    } catch (cause) {
      if (alive) pushToast({ message: t("explore.create_from_template"), description: String(cause), kind: "error" });
    } finally { if (alive) pendingId.set(null); }
  };
  const wide = () => props.wide ?? windowSize().width >= 1040;
  return <View class="flex-1 min-h-0 min-w-0 gap-3 p-4" testID="explore-view">
    <Text role="header" class="text-lg font-semibold text-foreground">{t("explore.title")}</Text>
    <Text class="text-sm text-muted-foreground">{t("explore.intro")}</Text>
    <SearchField accessibilityLabel={t("explore.search")} placeholder={t("explore.search_placeholder")} value={query()} onChange={query.set} />
    <Tabs class="flex-row flex-wrap" accessibilityLabel={t("explore.categories")}>
      <Each of={["all", "coding", "ship", "research", "ops", "personal"]}>{(cat) => <Tab label={categoryLabel(cat())} size="sm" selected={category() === cat()} onPress={() => category.set(cat())} />}</Each>
    </Tabs>
    <If when={error()}><View class="gap-2"><Text role="alert" class="text-sm text-status-failed">{error()}</Text><Button label={t("common.retry")} size="sm" variant="outline" onPress={() => void load(category())} /></View></If>
    <If when={exploreLoading()}><Text class="text-xs text-muted-foreground">{t("common.loading")}</Text></If>
    <List each={entries()} keyExtractor={(entry) => entry.id} numColumns={wide() ? 2 : 1} estimatedItemSize={300}
      class="flex-1 min-h-0" contentClass="gap-3" accessibilityLabel={t("explore.title")}
      empty={<If when={!exploreLoading() && !error()}><EmptyState title={t("explore.no_matches")} instruction={t("explore.no_matches_instruction")} icon="compass" /></If>}>
      {(entry) => <ProofCard class="flex-1 min-w-0 m-1" testID={`explore-${entry().id}`} frameBar={<>
        <Each of={entry().tools.slice(0, 4)}>{(tool) => <ToolIcon sourceId={tool()} accessibilityLabel={tool()} size="sm" />}</Each>
        <Text class="flex-1 text-xs text-muted-foreground">{categoryLabel(entry().category)}</Text>
        <CapabilityShield pending={entry().requires_exec} />
      </>}>
        <Text role="header" class="text-base font-semibold text-foreground">{catalogLabel(entry(), "name")}</Text>
        <Text class="text-sm text-foreground-secondary">{catalogLabel(entry(), "tagline")}</Text>
        <EvidenceWell><Text class="text-xs text-foreground-secondary">{catalogLabel(entry(), "permissions")}</Text>
          <Text class="text-xs text-muted-foreground">{entry().tags.join(" · ")}</Text></EvidenceWell>
        <If when={entry().installed === false}><Text class="text-xs text-muted-foreground">{t("explore.not_installed_remote")}</Text></If>
        <View class="flex-row flex-wrap items-center gap-2">
          <Button label={t("explore.create_from_template")} icon="copy" size="sm" loading={pendingId() === entry().id}
            disabled={Boolean(pendingId()) || entry().installed === false} onPress={() => void remix(entry())} />
          <Button label={t("explore.ai_remix")} icon="sparkles" size="sm" variant="outline"
            disabled={Boolean(pendingId()) || entry().installed === false} onPress={() => { if (entry().installed !== false) aiSource.set(entry()); }} />
        </View>
      </ProofCard>}
    </List>
    <If when={aiSource()}>{(source) => <AiRemixDialog spaceId={source().id} name={catalogLabel(source(), "name")} cloneFirst={source().builtin}
      onClose={() => aiSource.set(null)} onOpenSpace={props.onOpenSpace} />}</If>
  </View>;
}
