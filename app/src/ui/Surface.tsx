import { split, Text, View, type JSX, type ViewProps } from "nsh";
import { Icon, type IconName } from "./Icon";
import { focusRing, hoverMotion, motionEase } from "./motion";
import { fontSize } from "./typography";

export interface ProofCardProps extends ViewProps {
  selected?: boolean;
  compact?: boolean;
  loading?: boolean;
  error?: boolean;
  /** One crisp metadata row: tool, branch/repo, elapsed, context. */
  frameBar?: JSX.Element;
  footer?: JSX.Element;
}

/** One proof frame. Inside it use EvidenceWell or Separator, never another ProofCard. */
export function ProofCard(props: ProofCardProps) {
  const [own, rest] = split(props, ["selected", "compact", "frameBar", "footer", "children", "class", "style", "loading", "error"]);
  return <View {...rest} disabled={props.disabled || own.loading} role={props.role ?? (props.onPress ? "button" : undefined)}
    accessibilityState={{ ...props.accessibilityState, selected: !!own.selected, busy: !!own.loading, invalid: !!own.error }}
    class={`rounded-(--radius) border ${own.selected ? "border-primary bg-primary-soft" : "border-border bg-card"} ${props.onPress ? "hover:bg-elevated hover:border-border-strong active:bg-accent-active" : ""} ${own.error ? "border-status-failed" : ""} disabled:opacity-45 ${focusRing} ${hoverMotion} ${own.class ?? ""}`}
    style={[{ transitionTimingFunction: motionEase }, own.style]}>
    <If when={own.frameBar}>
      <View class={`flex-row items-center gap-2 border-b border-border ${own.compact ? "min-h-6 px-2.5 py-0.5" : "min-h-7 px-3 py-1"}`}>{own.frameBar}</View>
    </If>
    <View class={`flex-1 ${own.compact ? "gap-1.5 p-2.5" : "gap-2 p-3"}`}><If when={own.loading} else={own.children}><Skeleton lines={3} /></If></View>
    <If when={own.footer}><View class={`flex-row items-center gap-2 border-t border-border ${own.compact ? "px-2.5 py-1.5" : "px-3 py-2"}`}>{own.footer}</View></If>
  </View>;
}

/** Unbordered inset evidence: one hierarchy, no nested cards or accent bars. */
export function EvidenceWell(props: ViewProps) {
  const [own, rest] = split(props, ["class", "children"]);
  return <View {...rest} class={`rounded-(--radius) bg-elevated p-2 ${own.class ?? ""}`}>{own.children}</View>;
}

export interface SkeletonProps { class?: string; lines?: number; }
/** Static placeholders replace spinners; telemetry never starts an ambient loop. */
export function Skeleton(props: SkeletonProps) {
  const lines = () => Array.from({ length: Math.max(1, Math.min(8, props.lines ?? 1)) }, (_, i) => i);
  return <View accessibilityElementsHidden class={`gap-2 ${props.class ?? ""}`}>
    <Each of={lines()}>{(line) => <View class={`h-3 rounded-(--radius) bg-muted ${line() === lines().length - 1 && lines().length > 1 ? "w-2/3" : "w-full"}`} />}</Each>
  </View>;
}

export interface EmptyStateProps {
  title: string;
  /** Concrete next step, not a generic "Nothing here" message. */
  instruction: string;
  icon?: IconName;
  action?: JSX.Element;
}

export function EmptyState(props: EmptyStateProps) {
  return <View class="items-start gap-2 py-6">
    <If when={props.icon}>{(icon) => <Icon name={icon()} tone="muted-foreground" />}</If>
    <Text role="header" class="font-semibold text-foreground" style={{ fontSize: fontSize("base") }}>{props.title}</Text>
    <Text class="text-muted-foreground max-w-xl" style={{ fontSize: fontSize("sm") }}>{props.instruction}</Text>
    {props.action}
  </View>;
}

/** Shortcuts are data, not action icons. */
export function Kbd(props: { children?: JSX.Element; label?: string }) {
  return <Text role="keyboardkey" class="rounded-(--radius) border border-border bg-muted px-1 py-0.5 font-mono tabular-nums text-muted-foreground" style={{ fontSize: fontSize("2xs") }}>
    {props.label ?? props.children}
  </Text>;
}

export function Separator(props: { orientation?: "horizontal" | "vertical"; class?: string }) {
  return <View accessibilityElementsHidden class={`${props.orientation === "vertical" ? "w-px self-stretch" : "h-px w-full"} bg-border ${props.class ?? ""}`} />;
}
