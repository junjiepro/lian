import { Text, View } from "nsh";
import { t } from "nsh/i18n";
import type { TaskStatus } from "../store/types";

export function statusDotClass(status: TaskStatus): string {
  switch (status) {
    case "waiting_input":
      return "bg-status-waiting";
    case "running":
      return "bg-status-running";
    case "succeeded":
      return "bg-status-ok";
    case "failed":
      return "bg-status-failed";
    default:
      return "bg-status-idle";
  }
}

export function statusPillClass(status: TaskStatus): string {
  switch (status) {
    case "waiting_input":
      return "bg-status-waiting-soft border-status-waiting/35";
    case "running":
      return "bg-status-running-soft border-status-running/30";
    case "succeeded":
      return "bg-status-ok-soft border-status-ok/30";
    case "failed":
      return "bg-status-failed-soft border-status-failed/35";
    default:
      return "bg-status-idle-soft border-border";
  }
}

export function statusTextClass(status: TaskStatus): string {
  switch (status) {
    case "waiting_input":
      return "text-status-waiting";
    case "running":
      return "text-status-running";
    case "succeeded":
      return "text-status-ok";
    case "failed":
      return "text-status-failed";
    default:
      return "text-status-idle";
  }
}

export function statusLabel(status: TaskStatus): string {
  switch (status) {
    case "waiting_input":
      return t("status.waiting_input");
    case "running":
      return t("status.running");
    case "succeeded":
      return t("status.succeeded");
    case "failed":
      return t("status.failed");
    case "idle":
      return t("status.idle");
    default:
      return t("status.unknown");
  }
}

export function StatusDot(props: { status: TaskStatus; size?: "sm" | "md" }) {
  const dim = () => (props.size === "md" ? "h-2.5 w-2.5" : "h-2 w-2");
  return <View class={`rounded-full ${dim()} ${statusDotClass(props.status)}`} />;
}

export function StatusBadge(props: { status: TaskStatus; label?: string }) {
  return (
    <View
      class={`flex-row items-center gap-1.5 rounded-full border px-2 py-0.5 ${statusPillClass(props.status)}`}
    >
      <StatusDot status={props.status} />
      <Text class={`text-xs font-medium ${statusTextClass(props.status)}`}>
        {props.label && props.label.length > 0 ? props.label : statusLabel(props.status)}
      </Text>
    </View>
  );
}
