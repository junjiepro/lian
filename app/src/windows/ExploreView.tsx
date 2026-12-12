import { cleanup, computed, effect, keymap, List, signal, Text, untracked, View, windowSize } from "nsh";
import { t } from "nsh/i18n";
import { aiRemixSpace, approveSpacePermissions, exploreCatalog, exploreLoading, fetchExploreCatalog, remixSpace } from "../store/daemon";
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

function stageStatus(status?: string): string | undefined {
  if (status === "done") return t("explore.stage_done");
  if (status === "failed") return t("explore.stage_failed");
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
  return `${t("capability.review_argv")}\n\n${commands.map((argv) => JSON.stringify(argv)).join("\n")}`;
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

interface AiRemixDialogProps { spaceId: string; name: string; onClose: () => void; onOpenSpace: (id: string) => void; }
/** The endpoint returns stages at completion; pending states are not simulated progress. */
export function AiRemixDialog(props: AiRemixDialogProps) {
  const prompt = signal("");
  const agent = signal("auto");
  const busy = signal(false);
  const response = signal<AiRemixResponse | null>(null);
  const error = signal<string | null>(null);
  let alive = true;
  cleanup(() => { alive = false; });
  // Own Escape while demand-mounted; otherwise Dashboard's canvas binding consumes it.
  // A focused native Select still takes the key first to dismiss its own popup.
  keymap.bind("escape", props.onClose, { when: "always" });
  const steps = ["stage", "edit", "validate", "swap"];
  const stepLabel = (step: string) => t(step === "stage" ? "explore.stage" : step === "edit" ? "explore.edit" : step === "validate" ? "explore.validate" : "explore.reload");
  const submit = async () => {
    if (busy() || !prompt().trim()) return;
    const input = prompt().trim();
    const opts = { agent: agent() === "auto" ? undefined : agent() };
    const id = props.spaceId;
    busy.set(true); error.set(null); response.set(null);
    try {
      let result = await aiRemixSpace(id, input, opts);
      if (!alive) return;
      response.set(result);
      if (result.requires_permission_approval || result.pending_exec.length > 0) {
        const review = await AlertDialog.show({ title: t("capability.diff"), description: permissionDescription(result.pending_exec),
          actions: [{ id: "cancel", label: t("common.cancel"), role: "cancel" }, { id: "approve", label: t("capability.grant") }] });
        if (!alive || review.action !== "approve") return;
        result = await aiRemixSpace(id, input, { ...opts, approve_new_permissions: true, approved_exec: result.pending_exec });
        if (!alive) return;
        response.set(result);
      }
      if (!result.ok || !result.space || result.requires_permission_approval || result.pending_exec.length > 0) {
        error.set(result.error || result.validation.errors.join("\n") || t("explore.ai_failed"));
        return;
      }
      pushToast({ message: t("explore.ai_complete"), description: result.space.manifest.name, kind: "success" });
      props.onOpenSpace(result.space.manifest.id);
      props.onClose();
    } catch (cause) { if (alive) error.set(String(cause)); }
    finally { if (alive) busy.set(false); }
  };
  return <Dialog open title={t("explore.ai_remix")} description={props.name} testID="ai-remix-dialog"
    onClose={props.onClose} onOpenChange={({ open }) => { if (!open) props.onClose(); }}
    footer={<><Button label={t("common.cancel")} variant="ghost" size="sm" onPress={props.onClose} />
      <Button label={t("explore.ai_run")} size="sm" loading={busy()} disabled={!prompt().trim()} onPress={() => void submit()} /></>}>
    <TextField label={t("explore.prompt_label")} placeholder={t("explore.remix_prompt")} value={prompt()} onChange={prompt.set}
      disabled={busy()} onSubmit={() => void submit()} />
    <Select accessibilityLabel={t("explore.agent")} value={agent()} onChange={(value) => agent.set(value ?? "auto")} disabled={busy()}
      items={[{ value: "auto", title: t("explore.auto") }, { value: "claude-code", title: "Claude Code" }, { value: "codex", title: "Codex" }, { value: "opencode", title: "OpenCode" }]} />
    <View class="flex-row flex-wrap gap-2 border-t border-border pt-3" accessibilityLabel={t("explore.stages")}>
      <Each of={steps}>{(step) => <View class="flex-row items-center gap-1.5">
        <Icon name={response()?.stages.find((stage) => stage.step === step())?.status === "done" ? "check" : response()?.stages.find((stage) => stage.step === step())?.status === "failed" ? "alert-triangle" : "more-horizontal"} size="sm" tone="muted-foreground" />
        <Text class="text-xs text-foreground-secondary">{stepLabel(step())}</Text>
        <Text class="text-xs text-muted-foreground">{stageStatus(response()?.stages.find((stage) => stage.step === step())?.status) ?? t(busy() ? "explore.pending" : "explore.not_started")}</Text>
      </View>}</Each>
    </View>
    <If when={response()}>{(result) => <View class="gap-1">
      <Each of={result().stages.filter((stage) => stage.detail)}>{(stage) => <Text class="text-xs text-muted-foreground">{stage().detail}</Text>}</Each>
      <Each of={result().validation.warnings}>{(warning) => <Text class="text-xs text-status-waiting">{warning()}</Text>}</Each>
    </View>}</If>
    <If when={error()}><Text role="alert" class="text-sm text-status-failed">{error()}</Text></If>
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
  const load = async (q: string, cat: string) => {
    const request = ++revision;
    error.set(null);
    try { await fetchExploreCatalog(q, cat); }
    catch (cause) { if (alive && request === revision) error.set(String(cause)); }
  };
  effect(() => {
    const q = query(); const cat = category();
    const timer = setTimeout(() => { untracked(() => void load(q, cat)); }, q ? 180 : 0);
    cleanup(() => clearTimeout(timer));
  });
  const entries = computed(() => {
    const terms = query().toLowerCase().trim().split(/\s+/).filter(Boolean);
    return exploreCatalog().filter((entry) => (category() === "all" || entry.category === category())
      && terms.every((term) => `${entry.name} ${entry.tagline} ${entry.tools.join(" ")} ${entry.tags.join(" ")}`.toLowerCase().includes(term)));
  });
  const remix = async (entry: ExploreSpaceEntry) => {
    if (pendingId()) return;
    pendingId.set(entry.id);
    try {
      let approve = false;
      if (entry.requires_exec) {
        const result = await AlertDialog.show({ title: t("capability.grant_title"), description: entry.permissions_summary,
          actions: [{ id: "cancel", label: t("common.cancel"), role: "cancel" },
            { id: "readonly", label: t("explore.remix_read_only") }, { id: "approve", label: t("explore.remix_approve") }] });
        if (!alive || !result.action || result.action === "cancel") return;
        approve = result.action === "approve";
      }
      // Clone without grants. Consent applies to the actual returned argv, never a catalog summary.
      const space = await remixSpace(entry.id, { approve_permissions: false });
      if (approve && alive && space.pending_exec.length > 0) await reviewSpacePermissions(space);
      if (!alive) return;
      pushToast({ message: t("explore.remixed"), description: space.manifest.name, kind: "success" });
      props.onOpenSpace(space.manifest.id);
    } catch (cause) {
      if (alive) pushToast({ message: t("explore.remix"), description: String(cause), kind: "error" });
    } finally { if (alive) pendingId.set(null); }
  };
  const wide = () => props.wide ?? windowSize().width >= 1040;
  return <View class="flex-1 min-h-0 min-w-0 gap-3 p-4" testID="explore-view">
    <Text role="header" class="text-lg font-semibold text-foreground">{t("explore.title")}</Text>
    <SearchField accessibilityLabel={t("explore.search")} placeholder={t("explore.search_placeholder")} value={query()} onChange={query.set} />
    <Tabs class="flex-row flex-wrap" accessibilityLabel={t("explore.categories")}>
      <Each of={["all", "coding", "ship", "research", "ops", "personal"]}>{(cat) => <Tab label={categoryLabel(cat())} size="sm" selected={category() === cat()} onPress={() => category.set(cat())} />}</Each>
    </Tabs>
    <If when={error()}><View class="gap-2"><Text role="alert" class="text-sm text-status-failed">{error()}</Text><Button label={t("common.retry")} size="sm" variant="outline" onPress={() => void load(query(), category())} /></View></If>
    <If when={exploreLoading()}><Text class="text-xs text-muted-foreground">{t("common.loading")}</Text></If>
    <List each={entries()} keyExtractor={(entry) => entry.id} numColumns={wide() ? 2 : 1} estimatedItemSize={268}
      class="flex-1 min-h-0" contentClass="gap-3" accessibilityLabel={t("explore.title")}
      empty={<If when={!exploreLoading() && !error()}><EmptyState title={t("explore.no_matches")} instruction={t("explore.no_matches_instruction")} icon="compass" /></If>}>
      {(entry) => <ProofCard class="flex-1 min-w-0 m-1" testID={`explore-${entry().id}`} frameBar={<>
        <Each of={entry().tools.slice(0, 4)}>{(tool) => <ToolIcon sourceId={tool()} accessibilityLabel={tool()} size="sm" />}</Each>
        <Text class="flex-1 text-xs text-muted-foreground">{categoryLabel(entry().category)}</Text>
        <CapabilityShield pending={entry().requires_exec} />
      </>}>
        <Text role="header" class="text-base font-semibold text-foreground">{entry().name}</Text>
        <Text class="text-sm text-foreground-secondary">{entry().tagline}</Text>
        <EvidenceWell><Text class="text-xs text-foreground-secondary">{entry().permissions_summary}</Text>
          <Text class="text-xs text-muted-foreground">{entry().tags.join(" · ")}</Text></EvidenceWell>
        <View class="flex-row flex-wrap items-center gap-2">
          <Button label={t("explore.remix")} icon="copy" size="sm" loading={pendingId() === entry().id} disabled={Boolean(pendingId())} onPress={() => void remix(entry())} />
          <Button label={t("explore.ai_remix")} icon="sparkles" size="sm" variant="outline" disabled={Boolean(pendingId())} onPress={() => aiSource.set(entry())} />
        </View>
      </ProofCard>}
    </List>
    <If when={aiSource()}>{(source) => <AiRemixDialog spaceId={source().id} name={source().name} onClose={() => aiSource.set(null)} onOpenSpace={props.onOpenSpace} />}</If>
  </View>;
}
