import { computed, Scroll as ScrollView, signal, Text, View, type JSX } from "nsh";
import { t } from "nsh/i18n";
import {
  clearPickedArtifacts,
  compareOpen,
  deliveredArtifacts,
  formatRelativeTime,
  nowTick,
  pickedArtifactIds,
  openInspector,
  togglePickArtifact,
  type DeliveredArtifact,
} from "../store/daemon";
import {
  Button,
  ContextMeter,
  Icon,
  motionDistance,
  motionDuration,
  popupMotionStyle,
  prefersReducedMotion,
  resolveToolId,
  Separator,
  ToolIcon,
} from "../ui";
import { archiveArtifactsWithUndo, ArtifactPreview } from "./ArtifactCard";

export interface CompareBarProps {
  onInspectTask?: (taskId: string, artifactId?: string) => void;
}

const compareBusy = signal(false);
const compareWinnerId = signal<string | null>(null);

const selectedArtifacts = computed(() => {
  const byId = new Map(deliveredArtifacts().map((artifact) => [artifact.id, artifact]));
  return pickedArtifactIds().slice(0, 3).flatMap((id) => {
    const artifact = byId.get(id);
    return artifact ? [artifact] : [];
  });
});

function removePicks(ids: string[]) {
  for (const id of ids) if (pickedArtifactIds().includes(id)) togglePickArtifact(id);
}

async function archiveSelectedArtifacts() {
  if (compareBusy()) return;
  const ids = selectedArtifacts().map((artifact) => artifact.id);
  compareBusy.set(true);
  try {
    if (await archiveArtifactsWithUndo(ids)) {
      removePicks(ids);
      if (selectedArtifacts().length < 2) compareOpen.set(false);
    }
  } finally { compareBusy.set(false); }
}

async function pickWinningArtifact(id: string) {
  if (compareBusy() || !selectedArtifacts().some((artifact) => artifact.id === id)) return;
  const contenders = selectedArtifacts().filter((artifact) => artifact.id !== id).map((artifact) => artifact.id);
  compareBusy.set(true);
  compareWinnerId.set(id);
  try {
    if (await archiveArtifactsWithUndo(contenders)) {
      removePicks(contenders);
      compareOpen.set(false); // Keep the winning proof marked; this never merges a Git branch.
    }
  } finally { compareBusy.set(false); compareWinnerId.set(null); }
}

function ContactCompareStrip(props: { children?: JSX.Element }) {
  const shown = signal(prefersReducedMotion());
  return <View testID="contact-compare-bar" onLayout={() => shown.set(true)}
    class="shrink-0 flex-row flex-wrap items-center gap-2 bg-popover border-t border-primary px-4 py-2"
    style={[popupMotionStyle(motionDuration.layout), {
      opacity: prefersReducedMotion() || shown() ? 1 : 0,
      transform: [{ translateY: prefersReducedMotion() || shown() ? 0 : motionDistance.compare }],
    }]}>{props.children}</View>;
}

function CompareColumn(props: {
  artifact: DeliveredArtifact;
  disabled: boolean;
  loading: boolean;
  onPickWinner: (artifactId: string) => void;
  onInspectTask?: (taskId: string, artifactId?: string) => void;
}) {
  const task = () => props.artifact.task;
  const hasContext = () => task().telemetry?.context_used_tokens != null
    && task().telemetry?.context_max_tokens != null && task().telemetry!.context_max_tokens! > 0;
  return <View testID={`compare-artifact-${props.artifact.id}`} class="flex-1 min-w-0 gap-3 rounded-(--radius) border border-border bg-card p-3.5">
    <View class="min-h-7 flex-row items-center gap-2">
      <ToolIcon toolId={resolveToolId(task().source_id, task().kind)} size="sm" />
      <Text class="flex-1 min-w-0 font-mono text-xs text-muted-foreground line-clamp-1">{task().telemetry?.git_branch || task().source_id}</Text>
      <Text class="shrink-0 font-mono tabular-nums text-xs text-muted-foreground">{formatRelativeTime(props.artifact.created_at, nowTick())}</Text>
    </View>
    <Text role="header" class="text-base font-semibold text-foreground line-clamp-2">{props.artifact.title}</Text>
    <ArtifactPreview artifact={props.artifact} />
    <Text class="text-sm text-foreground-secondary line-clamp-3">{props.artifact.summary}</Text>
    <View class="flex-row flex-wrap items-center gap-3">
      <If when={hasContext()}><View class="w-28"><ContextMeter value={task().telemetry!.context_used_tokens! / task().telemetry!.context_max_tokens! * 100} /></View></If>
      <If when={task().telemetry?.cost_usd != null}>
        <Text class="font-mono tabular-nums text-xs text-muted-foreground">{t("inspector.cost")}: ${task().telemetry!.cost_usd!.toFixed(2)}</Text>
      </If>
    </View>
    <View class="flex-1" />
    <Separator />
    <View class="flex-row flex-wrap items-center gap-2">
      <Button label={t("compare.pick_winner")} icon="check" variant="primary" size="sm"
        disabled={props.disabled} loading={props.loading} onPress={() => props.onPickWinner(props.artifact.id)} />
      <Button label={t("common.inspect")} icon="eye" variant="secondary" size="sm" disabled={props.disabled}
        onPress={() => (props.onInspectTask ?? openInspector)(props.artifact.task_id, props.artifact.id)} />
    </View>
  </View>;
}

/** Inline side-by-side Contact Compare workspace — never interrupts with a modal dialog. */
export function ContactComparePanel(props: CompareBarProps) {
  return <ScrollView testID="contact-compare-panel" class="flex-1 min-w-0 min-h-0 bg-background" contentClass="p-4 gap-4">
    <View class="flex-row flex-wrap items-center justify-between gap-3 border-b border-border pb-3">
      <View class="flex-1 min-w-0 gap-0.5">
        <Text role="header" class="text-base font-semibold text-foreground">{t("compare.title")}</Text>
        <Text class="text-xs text-muted-foreground">{t("compare.instruction")}</Text>
      </View>
      <Button label={t("common.close")} icon="x" variant="secondary" size="sm" onPress={() => compareOpen.set(false)} />
    </View>
    <View class="flex-row items-stretch gap-3">
      <Each of={selectedArtifacts()} key={(artifact) => artifact.id}>
        {(artifact, index) => <>
          <If when={index() > 0}><Separator orientation="vertical" /></If>
          <CompareColumn artifact={artifact()} disabled={compareBusy()} loading={compareWinnerId() === artifact().id}
            onPickWinner={(id) => void pickWinningArtifact(id)} onInspectTask={props.onInspectTask} />
        </>}
      </Each>
    </View>
  </ScrollView>;
}

/** A bounded Contact Compare workflow: compare 2–3 proofs inline and cull only selected contenders. */
export function CompareBar(_props: CompareBarProps) {
  const openCompare = () => { if (selectedArtifacts().length >= 2 && !compareBusy()) compareOpen.set(true); };
  return <If when={pickedArtifactIds().length > 0}>
    <ContactCompareStrip>
      <View class="flex-row items-center gap-1 rounded-full bg-primary-soft px-2 py-1">
        <Icon name="check" size="sm" tone="primary" />
        <Text class="font-mono tabular-nums text-xs text-primary">{t("compare.selected_count", { count: pickedArtifactIds().length })}</Text>
      </View>
      <Button label={compareOpen() ? t("common.close") : t("compare.side_by_side")} icon={compareOpen() ? "x" : "columns"} variant="primary" size="sm"
        disabled={selectedArtifacts().length < 2 || compareBusy()} onPress={() => compareOpen() ? compareOpen.set(false) : openCompare()} />
      <Button label={t("compare.pick_winner")} icon="check" variant="secondary" size="sm"
        disabled={selectedArtifacts().length < 2 || compareBusy()} onPress={openCompare} />
      <Button label={t("compare.archive")} icon="archive" variant="secondary" size="sm"
        disabled={selectedArtifacts().length === 0 || compareBusy()} loading={compareBusy() && compareWinnerId() === null} onPress={() => void archiveSelectedArtifacts()} />
      <Button label={t("common.clear")} variant="ghost" size="sm" disabled={compareBusy()} onPress={clearPickedArtifacts} />
    </ContactCompareStrip>
  </If>;
}
