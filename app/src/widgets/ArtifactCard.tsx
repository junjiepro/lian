import { Clipboard, Image, openUrl, platform, resource, signal, Text, View } from "nsh";
import { t } from "nsh/i18n";
import {
  archiveArtifact,
  daemonHttpUrl,
  fetchArtifactContent,
  fetchArtifactImage,
  isWebLocalMode,
  formatRelativeTime,
  invokeTaskAction,
  isCloudMode,
  nowTick,
  openInspector,
  openLocalArtifact,
  pickedArtifactIds,
  togglePickArtifact,
} from "../store/daemon";
import type { ArtifactItem, TaskItem } from "../store/types";
import {
  Button,
  CheckboxField,
  ContextMenu,
  ContextMeter,
  EvidenceWell,
  DiffEvidence,
  MarkdownEvidence,
  Icon,
  IconButton,
  LinkButton,
  MenuItem,
  MenuSeparator,
  motionDuration,
  motionScale,
  popupMotionStyle,
  prefersReducedMotion,
  ProofCard,
  pushToast,
  resolveToolId,
  Separator,
  Tooltip,
} from "../ui";
import { ToolIcon } from "../ui";
import { HandoffMenu, runHandoff } from "./HandoffMenu";

export interface ArtifactCardProps {
  artifact: ArtifactItem;
  task: TaskItem;
  picked?: boolean;
  focused?: boolean;
  compact?: boolean;
  onTogglePick?: (artifactId: string) => void;
  onInspect?: (taskId: string, artifactId?: string) => void;
  onFocusTerminal?: (taskId: string) => void;
  onArchive?: (artifactId: string) => void;
}

function record(value: unknown): Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? value as Record<string, unknown> : {};
}

function excerpt(value: unknown, maxLength = 600): string {
  return typeof value === "string" ? value.trim().slice(0, maxLength) : "";
}

function numeric(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) ? value : undefined;
}

export function imageSource(artifact: ArtifactItem): string | undefined {
  for (const candidate of [artifact.preview?.image_path, artifact.preview?.path, artifact.uri]) {
    if (typeof candidate !== "string") continue;
    const source = candidate.trim();
    if (/^data:image\//i.test(source) || /^https?:\/\//i.test(source)) return source;
    if (/\.(png|jpe?g|gif|webp|avif|bmp|svg)(?:[?#].*)?$/i.test(source)
      && (/^[a-z]:[\\/]/i.test(source) || /^(?:file:|asset:)/i.test(source) || !/^[a-z][a-z\d+.-]*:/i.test(source))) {
      if (isCloudMode()) continue; // A cloud browser cannot read a workstation path.
      if (isWebLocalMode()) return `${daemonHttpUrl()}/v1/artifacts/file?task_id=${encodeURIComponent(artifact.task_id)}&artifact_id=${encodeURIComponent(artifact.id)}`;
      if (/^(?:file:|asset:)/i.test(source)) return source;
      const path = source.replace(/\\/g, "/");
      if (path.startsWith("//")) return new URL(`file:${path}`).toString();
      if (path.startsWith("/") || /^[a-z]:\//i.test(path)) {
        const url = new URL("file:///"); url.pathname = path.startsWith("/") ? path : `/${path}`; return url.toString();
      }
      return source;
    }
  }
  return undefined;
}

function useArtifactImageSource(artifact: () => ArtifactItem) {
  const key = () => {
    const item = artifact(); const source = imageSource(item);
    return !isCloudMode() && !isWebLocalMode() && source?.startsWith("file:")
      ? JSON.stringify([daemonHttpUrl(), item.task_id, item.id, source]) : undefined;
  };
  const image = resource(key, async (key) => {
    const [, taskId, artifactId] = JSON.parse(key) as string[];
    return { key, source: await fetchArtifactImage(taskId, artifactId) };
  });
  return () => key() ? image()?.key === key() ? image()!.source : undefined : imageSource(artifact());
}

function ArtifactMarkdown(props: { text: string; compact?: boolean }) {
  return <MarkdownEvidence markdown={props.text} compact={props.compact} renderImage={(image) =>
    <If when={/^(?:https?:\/\/|data:image\/)/i.test(image.src)}
      else={<Text class="text-xs text-muted-foreground">{image.alt || t("artifact.preview_unavailable")}</Text>}>
      <Image src={image.src} accessibilityLabel={image.alt || t("artifact.open")} fadeDuration={0} class="w-full h-40" style={{ objectFit: "contain" }} />
    </If>} />;
}

function isDiff(artifact: ArtifactItem, text: string): boolean {
  return artifact.kind === "diff_summary" || /^(?:diff --git |@@[^\n]*@@)/m.test(text);
}

/** Provenance is not a verified file/diff when an extractor only summarized the task. */
export function isInferredArtifact(artifact: ArtifactItem): boolean {
  return artifact.inferred === true || (artifact.id.startsWith("space:") && !artifact.uri && !artifact.preview);
}

export function InferredArtifactBadge(props: { artifact: ArtifactItem }) {
  return <If when={isInferredArtifact(props.artifact)}><View class="self-start rounded-full bg-muted px-2 py-0.5"
    tooltip={<Tooltip label={t("palette.inferred_notice")} />} accessibilityDescription={t("palette.inferred_notice")}>
    <Text class="text-xs text-muted-foreground">{t("palette.inferred_badge")}</Text>
  </View></If>;
}

/** Local paths include Windows drive/UNC paths, not arbitrary URL schemes. */
export function localArtifactPath(artifact: ArtifactItem): string | undefined {
  for (const value of [artifact.uri, artifact.preview?.path, artifact.preview?.image_path]) {
    if (typeof value !== "string" || !value.trim()) continue;
    const path = value.trim();
    if (/^file:/i.test(path) || /^[a-z]:[\\/]/i.test(path) || !/^[a-z][a-z\d+.-]*:/i.test(path)) return path;
  }
  return undefined;
}

export async function openArtifactFile(artifactId: string): Promise<void> {
  try {
    const result = await openLocalArtifact(artifactId);
    if (!result.ok) throw new Error(result.message || t("palette.no_evidence"));
  } catch (cause) {
    pushToast({ message: t("palette.file_unavailable", { cause: cause instanceof Error ? cause.message : String(cause) }), kind: "error" });
  }
}

function artifactEvidenceText(artifact: ArtifactItem): string {
  const preview = artifact.preview ?? {};
  for (const value of [preview.text, preview.diff, preview.markdown, preview.content, preview.md_excerpt, preview.excerpt]) {
    if (typeof value === "string" && value.trim()) return value;
  }
  const lines = preview.summary_lines ?? preview.lines;
  if (Array.isArray(lines)) return lines.filter((line): line is string => typeof line === "string").join("\n");
  if (artifact.kind === "metric_snapshot") return JSON.stringify(preview.metrics ?? preview, null, 2);
  return "";
}

/** Demand-mounted full evidence. The enclosing panel/dialog owns vertical scrolling. */
export function ArtifactEvidence(props: { artifact: ArtifactItem }) {
  const imageSize = signal<{ src: string; width: number; height: number } | null>(null);
  const failedImage = signal<string | null>(null);
  const image = useArtifactImageSource(() => props.artifact);
  const content = resource(() => !isCloudMode() && localArtifactPath(props.artifact) && props.artifact.kind !== "screenshot"
    && (typeof props.artifact.preview?.text !== "string" || !props.artifact.preview.text.trim() || props.artifact.preview?.truncated === true)
    ? props.artifact.id : undefined, async (id) => ({ id, ...await fetchArtifactContent(id) }));
  // A resource keeps its old value during reload; never show another artifact's file.
  const loaded = () => content()?.id === props.artifact.id ? content() : undefined;
  const text = () => loaded()?.ok && loaded()?.content !== undefined ? loaded()!.content! : artifactEvidenceText(props.artifact);
  return <View class="gap-2 min-w-0" testID={`artifact-evidence-${props.artifact.id}`}>
    <InferredArtifactBadge artifact={props.artifact} />
    <If when={isInferredArtifact(props.artifact)}><Text class="text-xs text-muted-foreground">{t("palette.inferred_notice")}</Text></If>
    <If when={props.artifact.kind === "screenshot"} else={<>
      <If when={content.state() === "pending" || content.state() === "refreshing"}><Text class="text-sm text-muted-foreground">{t("palette.loading_content")}</Text></If>
      <If when={text()} else={<Text class="text-sm text-muted-foreground">{t("palette.no_evidence")}</Text>}>
        <EvidenceWell>
          <If when={isDiff(props.artifact, text())} else={<If when={props.artifact.kind === "report_md" || typeof props.artifact.preview?.markdown === "string" || /\.md(?:[?#].*)?$/i.test(localArtifactPath(props.artifact) ?? "")}
            else={<Text class="font-mono text-sm text-foreground-secondary select-text">{text()}</Text>}>
            <ArtifactMarkdown text={text()} />
          </If>}><DiffEvidence text={text()} /></If>
        </EvidenceWell>
      </If>
      <If when={loaded()?.truncated}><Text class="text-xs text-muted-foreground">{t("palette.view_full_evidence")} · {t("palette.open_local_file")}</Text></If>
      <If when={content.error() || (loaded() && !loaded()!.ok)}><Text role="alert" class="text-sm text-status-failed">
        {t("palette.file_unavailable", { cause: loaded()?.error || String(content.error() || t("palette.no_evidence")) })}
      </Text></If>
    </>}>
      <If when={image() && failedImage() !== image() && platform.idiom !== "terminal"}
        else={<Text class="text-sm text-muted-foreground">{t("artifact.preview_unavailable")}</Text>}>
        <Image src={image()} accessibilityLabel={props.artifact.title} fadeDuration={0} class="w-full rounded-(--radius)"
          style={{ objectFit: "contain", aspectRatio: imageSize()?.src === image() ? imageSize()!.width / imageSize()!.height : undefined }}
          onLoad={({ size }) => { if (size.width > 0 && size.height > 0) imageSize.set({ src: image()!, width: size.width, height: size.height }); }}
          onError={() => failedImage.set(image() ?? null)} />
      </If>
    </If>
    <If when={/^https?:\/\//i.test(props.artifact.uri?.trim() ?? "")}><LinkButton label={t("artifact.open")} href={props.artifact.uri!.trim()} size="sm" /></If>
    <If when={localArtifactPath(props.artifact)}><View class="gap-2">
      <Text class="font-mono text-xs text-muted-foreground select-text">{loaded()?.path || localArtifactPath(props.artifact)}</Text>
      <If when={!isCloudMode()} else={<Text class="text-xs text-muted-foreground">{t("cloud.local_only_feature")}</Text>}>
        <Button label={t("palette.open_local_file")} icon="folder" size="sm" variant="outline" onPress={() => void openArtifactFile(props.artifact.id)} />
      </If>
    </View></If>
  </View>;
}

interface PreviewMetric { label: string; value: string; }
function previewMetrics(artifact: ArtifactItem): PreviewMetric[] {
  const metrics = artifact.preview?.metrics;
  if (Array.isArray(metrics)) {
    return metrics.slice(0, 6).flatMap((item) => {
      const row = record(item);
      const label = excerpt(row.label, 80);
      const value = row.value;
      return label && (typeof value === "string" || typeof value === "number")
        ? [{ label, value: `${String(value).slice(0, 100)}${typeof row.unit === "string" ? ` ${row.unit}` : ""}` }] : [];
    });
  }
  return Object.entries(record(metrics ?? artifact.preview)).slice(0, 6).flatMap(([label, value]) =>
    typeof value === "number" || typeof value === "string" || typeof value === "boolean"
      ? [{ label, value: String(value).slice(0, 100) }] : []);
}

/** Shared real evidence for a gallery proof and its side-by-side comparison column. */
export function ArtifactPreview(props: { artifact: ArtifactItem; compact?: boolean }) {
  const failedSource = signal<string | null>(null);
  const image = useArtifactImageSource(() => props.artifact);
  const preview = () => props.artifact.preview ?? {};
  const diff = () => record(preview().diff_stats ?? preview());
  const inserted = () => numeric(diff().insertions ?? diff().additions ?? diff().ins);
  const deleted = () => numeric(diff().deletions ?? diff().removed ?? diff().del);
  const files = () => numeric(diff().files_changed ?? diff().file_count ?? diff().files)
    ?? (Array.isArray(preview().files) ? (preview().files as unknown[]).length : undefined);
  const diffLines = () => {
    const limit = props.compact ? 1 : 4;
    const lines = preview().summary_lines ?? preview().lines;
    if (Array.isArray(lines)) {
      return lines.slice(0, limit).filter((line): line is string => typeof line === "string").map((line) => line.slice(0, 180));
    }
    const text = excerpt(preview().diff ?? preview().md_excerpt);
    return text ? text.split("\n").slice(0, limit) : [];
  };
  const report = () => excerpt(preview().md_excerpt ?? preview().excerpt ?? preview().markdown ?? preview().content ?? preview().text ?? props.artifact.summary);
  const uri = () => props.artifact.uri?.trim() ?? "";
  const webUri = () => /^https?:\/\//i.test(uri());
  const state = () => excerpt(preview().status ?? preview().state, 40);

  return <EvidenceWell class={`min-w-0 overflow-hidden ${props.compact ? "gap-1 py-1.5 px-2" : "gap-2"}`}>
    <InferredArtifactBadge artifact={props.artifact} />
    <If when={props.artifact.kind === "screenshot"}>
      <If when={image() && failedSource() !== image() && platform.idiom !== "terminal"}
        else={<View class="min-h-24 justify-center gap-2">
          <Icon name="eye" tone="muted-foreground" />
          <Text class="text-sm text-muted-foreground line-clamp-2">{t("artifact.preview_unavailable")}</Text>
        </View>}>
        <Image src={image()} accessibilityLabel={props.artifact.title} fadeDuration={0}
          onError={() => failedSource.set(image() ?? null)}
          class="w-full h-40 rounded-(--radius)"
          style={[popupMotionStyle(motionDuration.layout), { objectFit: "contain", transform: [{ scale: 1 }] }]}
          hoverStyle={{ transform: [{ scale: prefersReducedMotion() ? 1 : motionScale.preview }] }} />
      </If>
    </If>
    <If when={props.artifact.kind === "diff_summary"}>
      <View class="flex-row items-center gap-3">
        <Icon name="git-branch" size="sm" tone="muted-foreground" />
        <If when={inserted() !== undefined}><Text class="font-mono tabular-nums text-sm text-status-ok">+{inserted()}</Text></If>
        <If when={deleted() !== undefined}><Text class="font-mono tabular-nums text-sm text-status-failed">-{deleted()}</Text></If>
        <If when={files() !== undefined}><Text class="font-mono tabular-nums text-xs text-muted-foreground">{files()} {t("artifact.files")}</Text></If>
      </View>
      <DiffEvidence text={artifactEvidenceText(props.artifact) || diffLines().join("\n")} limit={props.compact ? 6 : 12} />
    </If>
    <If when={props.artifact.kind === "preview_url" || props.artifact.kind === "pull_request"}>
      <View class="flex-row items-center gap-2">
        <Icon name={props.artifact.kind === "pull_request" ? "git-pull-request" : "arrow-up-right"} size="sm" tone="muted-foreground" />
        <If when={uri()} else={<Text class="text-sm text-muted-foreground">{t("artifact.preview_unavailable")}</Text>}>
          <If when={webUri()} else={<Text class="flex-1 min-w-0 font-mono text-xs text-foreground-secondary line-clamp-1">{uri()}</Text>}>
            <View class="flex-1 min-w-0"><LinkButton label={uri()} href={uri()} size="xs" /></View>
          </If>
        </If>
      </View>
      <If when={state()}><View class="self-start rounded-(--radius) bg-muted px-2 py-0.5">
        <Text class="text-xs text-foreground-secondary">{state()}</Text>
      </View></If>
    </If>
    <If when={props.artifact.kind === "report_md"}>
      <ArtifactMarkdown text={report() || t("artifact.preview_unavailable")} compact />
    </If>
    <If when={props.artifact.kind === "metric_snapshot"}>
      <If when={previewMetrics(props.artifact).length > 0}
        else={<Text class="text-sm text-muted-foreground line-clamp-3">{report() || t("artifact.preview_unavailable")}</Text>}>
        <Each of={previewMetrics(props.artifact)} key={(metric) => metric.label}>
          {(metric) => <View class="flex-row items-center justify-between gap-3">
            <Text class="flex-1 min-w-0 text-xs text-muted-foreground line-clamp-1">{metric().label}</Text>
            <Text class="font-mono tabular-nums text-sm text-foreground">{metric().value}</Text>
          </View>}
        </Each>
      </If>
    </If>
    <If when={props.artifact.kind === "file"}>
      <View class="flex-row items-center gap-2">
        <Icon name="folder" size="sm" tone="muted-foreground" />
        <Text class="flex-1 min-w-0 font-mono text-xs text-foreground-secondary line-clamp-2">
          {excerpt(preview().path, 240) || uri() || props.artifact.title}
        </Text>
      </View>
      <If when={report()}><Text class="text-sm text-foreground-secondary line-clamp-3">{report()}</Text></If>
    </If>
  </EvidenceWell>;
}

/** Archive a bounded selection; even a partial success remains reversible and is reported. */
export async function archiveArtifactsWithUndo(ids: string[]): Promise<boolean> {
  const unique = [...new Set(ids)];
  if (unique.length === 0) return true;
  const results = await Promise.all(unique.map(async (id) => {
    try {
      const result = await archiveArtifact(id, true);
      if (!result.ok) throw new Error(result.id);
      return { id, error: null };
    } catch (error) { return { id, error: String(error) }; }
  }));
  const archived = results.filter((result) => result.error === null).map((result) => result.id);
  if (archived.length > 0) pushToast({
    message: archived.length === 1 ? t("artifact.archived") : `${t("artifact.archived")} (${archived.length})`,
    undo: () => {
      void Promise.all(archived.map(async (id) => {
        try {
          const result = await archiveArtifact(id, false);
          if (!result.ok) throw new Error(result.id);
        } catch (error) { pushToast({ message: t("common.undo"), description: String(error), kind: "error" }); }
      }));
    },
  });
  const failures = results.filter((result) => result.error !== null);
  if (failures.length > 0) pushToast({ message: t("artifact.archive"), description: failures.map((result) => result.error).join("; "), kind: "error" });
  return failures.length === 0;
}

/** Outcome-first proof with one frame, real evidence, Contact Pick and reversible Archive. */
export function ArtifactCard(props: ArtifactCardProps) {
  const archiving = signal(false);
  const picked = () => props.picked ?? pickedArtifactIds().includes(props.artifact.id);
  const togglePick = () => (props.onTogglePick ?? togglePickArtifact)(props.artifact.id);
  const inspect = () => (props.onInspect ?? openInspector)(props.task.id, props.artifact.id);
  const focusTerminal = () => props.onFocusTerminal ? props.onFocusTerminal(props.task.id) : invokeTaskAction(props.task.id, "focus");
  const webUri = () => /^https?:\/\//i.test(props.artifact.uri?.trim() ?? "");
  const open = async () => {
    if (!webUri()) { inspect(); return; }
    try {
      const result = await openUrl(props.artifact.uri!.trim());
      if (!result.opened) inspect();
    } catch (error) { pushToast({ message: t("artifact.open"), description: String(error), kind: "error" }); }
  };
  const archive = async () => {
    if (archiving()) return;
    if (props.onArchive) { props.onArchive(props.artifact.id); return; }
    archiving.set(true);
    try { await archiveArtifactsWithUndo([props.artifact.id]); }
    finally { archiving.set(false); }
  };
  const copyTarget = () => props.artifact.uri?.trim()
    || excerpt(props.artifact.preview?.image_path, 2048) || excerpt(props.artifact.preview?.path, 2048);
  const copyUri = async () => {
    const target = copyTarget();
    if (!target) return;
    try {
      if (await Clipboard.writeText(target) === "failed") throw new Error(t("actions.copy_link"));
    } catch (error) { pushToast({ message: t("actions.copy_link"), description: String(error), kind: "error" }); }
  };
  const hasContext = () => props.task.telemetry?.context_used_tokens != null
    && props.task.telemetry.context_max_tokens != null && props.task.telemetry.context_max_tokens > 0;
  const contextPercent = () => (props.task.telemetry!.context_used_tokens! / props.task.telemetry!.context_max_tokens!) * 100;

  return <ContextMenu trigger={
    <ProofCard selected={props.picked || props.focused} compact={props.compact} testID={`artifact-${props.artifact.id}`}
      accessibilityLabel={props.artifact.title} class="flex-1 group hover:border-border-strong"
      frameBar={<>
        <CheckboxField label={t("artifact.pick")} checked={picked()} onChange={togglePick} />
        <ToolIcon toolId={resolveToolId(props.task.source_id, props.task.kind)} size="sm" />
        <Text class="flex-1 min-w-0 font-mono text-xs text-muted-foreground line-clamp-1">{props.task.telemetry?.git_branch || props.task.source_id}</Text>
        <Text class="font-mono tabular-nums text-xs text-muted-foreground shrink-0">{formatRelativeTime(props.artifact.created_at, nowTick())}</Text>
        <If when={hasContext()}><View class="w-28 shrink-0"><ContextMeter value={contextPercent()} /></View></If>
      </>}>
      <ArtifactPreview artifact={props.artifact} compact={props.compact} />
      <View class={props.compact ? "gap-0.5" : "gap-1"}>
        <Text role="header" class={`${props.compact ? "text-sm line-clamp-1" : "text-base line-clamp-2"} font-semibold text-foreground`}>{props.artifact.title}</Text>
        <If when={props.artifact.summary}><Text class={`${props.compact ? "text-xs line-clamp-1" : "text-sm line-clamp-3"} text-foreground-secondary`}>{props.artifact.summary}</Text></If>
      </View>
      <View class="flex-1" />
      <If when={!props.compact}><Separator /></If>
      <View class="flex-row flex-wrap items-center gap-2">
        <Button label={webUri() ? t("common.open") : t("common.inspect")} icon={webUri() ? "arrow-up-right" : "eye"} size={props.compact ? "xs" : "sm"} variant="primary" onPress={() => void open()} />
        <If when={!isCloudMode() && localArtifactPath(props.artifact)}><Button label={t("palette.open_local_file")} icon="folder"
          size={props.compact ? "xs" : "sm"} variant="outline" onPress={() => void openArtifactFile(props.artifact.id)} /></If>
        <Button label={picked() ? t("artifact.picked") : t("artifact.pick")} icon="check" selected={picked()} size={props.compact ? "xs" : "sm"} variant={picked() ? "primary" : "secondary"} onPress={togglePick} />
        <HandoffMenu taskId={props.task.id} spaceId={props.artifact.space_id ?? props.task.space_id ?? undefined} compact={props.compact} />
        <IconButton icon="terminal" size={props.compact ? "xs" : "sm"} accessibilityLabel={t("actions.jump_to_terminal")} shortcut="f" onPress={focusTerminal} />
        <IconButton icon="archive" size={props.compact ? "xs" : "sm"} accessibilityLabel={t("artifact.archive")} loading={archiving()} onPress={() => void archive()} />
      </View>
    </ProofCard>
  }>
    <MenuItem label={t("palette.view_full_evidence")} icon="eye" onSelect={inspect} />
    <If when={localArtifactPath(props.artifact)}><MenuItem label={t("palette.open_local_file")} icon="folder" disabled={isCloudMode()}
      onSelect={() => void openArtifactFile(props.artifact.id)} /></If>
    <MenuItem label={t("actions.jump_to_terminal")} icon="terminal" shortcut="f" onSelect={focusTerminal} />
    <MenuItem label={props.artifact.uri ? t("actions.copy_link") : t("common.copy")} icon="copy" disabled={!copyTarget()} onSelect={() => void copyUri()} />
    <MenuItem label={t("actions.hand_off_to_tool", { tool: "Codex" })} icon="share-2" shortcut="h" onSelect={() => void runHandoff(props.task.id, "codex")} />
    <MenuItem label={t("handoff.copy_lcp")} icon="copy" onSelect={() => void runHandoff(props.task.id, "clipboard")} />
    <MenuItem label={picked() ? t("artifact.picked") : t("artifact.pick")} icon="check" checked={picked()} onSelect={togglePick} />
    <MenuSeparator />
    <MenuItem label={t("artifact.archive")} icon="archive" loading={archiving()} onSelect={() => void archive()} />
  </ContextMenu>;
}
