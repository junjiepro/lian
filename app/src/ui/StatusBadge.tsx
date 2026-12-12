import { cleanup, createAnimatedValue, Text, View } from "nsh";
import { t } from "nsh/i18n";
import type { TaskStatus } from "../store/types";
import { Icon, type IconName } from "./Icon";
import { motionDuration, prefersReducedMotion } from "./motion";
import { fontSize } from "./typography";

export function statusDotClass(status: TaskStatus): string {
  switch (status) {
    case "waiting_input": return "bg-status-waiting";
    case "running": return "bg-status-running";
    case "succeeded": return "bg-status-ok";
    case "failed": return "bg-status-failed";
    default: return "bg-status-idle";
  }
}

export function statusPillClass(status: TaskStatus): string {
  switch (status) {
    case "waiting_input": return "bg-status-waiting-soft border-status-waiting/35";
    case "running": return "bg-status-running-soft border-status-running/30";
    case "succeeded": return "bg-status-ok-soft border-status-ok/30";
    case "failed": return "bg-status-failed-soft border-status-failed/35";
    default: return "bg-status-idle-soft border-border";
  }
}

export function statusTextClass(status: TaskStatus): string {
  switch (status) {
    case "waiting_input": return "text-status-waiting";
    case "running": return "text-status-running";
    case "succeeded": return "text-status-ok";
    case "failed": return "text-status-failed";
    default: return "text-status-idle";
  }
}

export function statusLabel(status: TaskStatus): string {
  switch (status) {
    case "waiting_input": return t("status.waiting_input");
    case "running": return t("status.running");
    case "succeeded": return t("status.succeeded");
    case "failed": return t("status.failed");
    case "idle": return t("status.idle");
    default: return t("status.unknown");
  }
}

function statusIcon(status: TaskStatus): IconName {
  switch (status) {
    case "waiting_input": return "alert-triangle";
    case "running": return "play";
    case "succeeded": return "check";
    case "failed": return "x";
    case "idle": return "pause";
    default: return "more-horizontal";
  }
}

function LiveDot(props: { status: TaskStatus }) {
  const opacity = createAnimatedValue(1);
  void opacity.keyframes([1, 0.45, 1], { duration: motionDuration.pulse, easing: "easeInOut", iterations: "infinite" });
  cleanup(() => opacity.set(1));
  return <View accessibilityElementsHidden class={`size-1.5 shrink-0 rounded-full ${statusDotClass(props.status)}`} style={{ opacity }} />;
}

/** Always 6pt, solid. Pulse is opt-in and mounted only for genuinely active running work. */
export function StatusDot(props: { status: TaskStatus; size?: "sm" | "md"; active?: boolean }) {
  return <If when={props.active && props.status === "running" && !prefersReducedMotion()}
    else={<View accessibilityElementsHidden class={`size-1.5 shrink-0 rounded-full ${statusDotClass(props.status)}`} />}>
    <LiveDot status={props.status} />
  </If>;
}

/** Text and Lucide shape accompany color; legacy status exports remain unchanged. */
export function StatusBadge(props: { status: TaskStatus; label?: string; active?: boolean }) {
  return <View class={`flex-row items-center gap-1.5 rounded-(--radius) border px-2 py-0.5 ${statusPillClass(props.status)}`}>
    <StatusDot status={props.status} active={props.active} />
    <Icon name={statusIcon(props.status)} size="sm" tone={props.status === "waiting_input" ? "status-waiting" : props.status === "running" ? "status-running" : props.status === "succeeded" ? "status-ok" : props.status === "failed" ? "status-failed" : "status-idle"} />
    <Text class={`font-medium ${statusTextClass(props.status)}`} style={{ fontSize: fontSize("xs") }}>
      {props.label && props.label.length > 0 ? props.label : statusLabel(props.status)}
    </Text>
  </View>;
}
