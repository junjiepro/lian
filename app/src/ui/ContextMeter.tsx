import { Text, View } from "nsh";
import { t } from "nsh/i18n";
import { Button } from "./Button";
import { Icon } from "./Icon";
import { Tooltip } from "./Tooltip";
import { fontSize } from "./typography";

const segments = Array.from({ length: 10 }, (_, index) => index);
export type ContextLevel = "normal" | "warning" | "critical";
export function contextLevel(percent: number): ContextLevel {
  return percent >= 92 ? "critical" : percent >= 80 ? "warning" : "normal";
}

export interface ContextMeterProps {
  value: number;
  onDistill?: () => void;
  disabled?: boolean;
  loading?: boolean;
}

/** Real context usage: exact fractional segments, a stable tabular value, no numeric motion. */
export function ContextMeter(props: ContextMeterProps) {
  const percent = () => Number.isFinite(props.value) ? Math.max(0, Math.min(100, props.value)) : 0;
  const level = () => contextLevel(percent());
  const description = () => level() === "critical" ? t("context.critical") : level() === "warning" ? t("context.warning") : undefined;
  const fill = () => level() === "critical" ? "bg-status-failed" : level() === "warning" ? "bg-status-waiting" : "bg-muted-foreground";
  const track = () => level() === "critical" ? "bg-status-failed-soft" : level() === "warning" ? "bg-status-waiting-soft" : "bg-muted";
  return <View class="flex-row items-center gap-2">
    <View role="progressbar" accessibilityLabel={t("context.usage")} accessibilityDescription={description()}
      accessibilityValue={{ min: 0, max: 100, now: percent(), text: t("context.used", { percent: Math.round(percent()) }) }}
      tooltip={<Tooltip label={[t("context.used", { percent: Math.round(percent()) }), description()].filter(Boolean).join(" · ")} />}
      class="h-1 min-w-20 flex-1 flex-row gap-0.5">
      <Each of={segments}>{(segment) => <View accessibilityElementsHidden class={`h-1 flex-1 overflow-hidden ${track()}`}>
        <View class={`h-1 ${fill()}`} style={{ width: `${Math.max(0, Math.min(100, (percent() - segment() * 10) * 10))}%` }} />
      </View>}</Each>
    </View>
    <If when={level() !== "normal"}><Icon name="alert-triangle" size="sm" tone={level() === "critical" ? "status-failed" : "status-waiting"} /></If>
    <Text class="font-mono tabular-nums text-foreground" style={{ fontSize: fontSize("xs") }}>{Math.round(percent())}%</Text>
    <If when={percent() >= 85 && props.onDistill}>
      <Button label={t("context.distill")} accessibilityLabel={t("capsule.distill")} size="xs" variant="ghost"
        tooltip={<Tooltip label={t("capsule.distill")} />} disabled={props.disabled} loading={props.loading} onPress={props.onDistill} />
    </If>
  </View>;
}
