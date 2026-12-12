import { cleanup, Overlay, platform, signal, Text, View } from "nsh";
import { t } from "nsh/i18n";
import { Toast as BaseToast, ToastManager, ToastStack, type ToastEntry } from "nsh/base";
import { Button, IconButton } from "./Button";
import { Icon } from "./Icon";
import { motionDuration, popupMotionStyle, prefersReducedMotion } from "./motion";
import { fontSize } from "./typography";

export interface ToastInput {
  message: string;
  description?: string;
  kind?: "info" | "success" | "error";
  /** Default 5s, 8s with an action; null leaves it until dismissed. */
  timeout?: number | null;
  action?: { label: string; onPress: () => void };
  undo?: () => void;
}

const entries = signal<ToastEntry[]>([]);
const messages = new Map<string, ToastInput>();
const expandedHosts = new Set<number>();
let manager: ToastManager | undefined;
let timer: ReturnType<typeof setInterval> | undefined;
let hosts = 0;
let nextId = 0;
let nextHostId = 0;
const toastMotion = { duration: motionDuration.layout, exitDuration: motionDuration.hover, collapsedPeek: 4, expandedGap: 8, collapsedScaleStep: 0.03, collapsedVisible: 3 };

function refresh() { entries.set(manager?.visible(3) ?? []); }
function stopClock() { if (timer !== undefined) clearInterval(timer); timer = undefined; }
function advance() {
  if (!manager) return;
  const result = manager.advance(expandedHosts.size > 0);
  for (const entry of result.removed) messages.delete(entry.id);
  if (result.changed) refresh();
  if (manager.isEmpty()) stopClock();
}
function startClock() {
  // One clock across all native windows; absolutely no idle polling.
  if (hosts > 0 && manager && !manager.isEmpty() && timer === undefined) {
    timer = setInterval(advance, motionDuration.hover);
  }
}

/** Bounded native toast queue. Undo uses localized copy unless an explicit action is supplied. */
export function pushToast(input: ToastInput | string): string {
  const toast = typeof input === "string" ? { message: input } : input;
  manager ??= new ToastManager(toastMotion);
  // Reuse the oldest slot during bursts; no unbounded retained messages or invisible backlog.
  const mounted = manager.entries();
  const id = mounted.length >= 5 ? mounted[0].id : `toast-${++nextId}`;
  messages.set(id, toast);
  manager.push(id, null, { timeout: toast.timeout === undefined ? (toast.action || toast.undo ? 8000 : 5000) : toast.timeout });
  refresh();
  startClock();
  return id;
}

export function dismissToast(id: string): void {
  if (manager?.dismiss(id)) { refresh(); startClock(); }
}

export function clearToasts(): void {
  manager?.dismissAll();
  refresh();
  startClock();
}

/** Mount once per surface. Native stack handles gesture dismissal, announcements and Escape. */
export function ToastHost() {
  const hostId = ++nextHostId;
  hosts += 1;
  startClock();
  cleanup(() => {
    expandedHosts.delete(hostId);
    hosts -= 1;
    if (hosts === 0) stopClock();
  });
  const mobile = !platform.desktop && platform.idiom !== "terminal";
  return <If when={entries().length > 0}>
    <Overlay class={mobile ? "absolute bottom-4 left-4 right-4" : "absolute bottom-4 right-4 w-80 max-w-full"}>
      <ToastStack placement={mobile ? "bottomCenter" : "bottomRight"}
        motion={prefersReducedMotion() ? { ...toastMotion, duration: 0, exitDuration: 0 } : toastMotion}
        onExpandedChange={({ expanded }) => { if (expanded) expandedHosts.add(hostId); else expandedHosts.delete(hostId); }}
        onCancel={() => { const latest = entries()[entries().length - 1]; if (latest) dismissToast(latest.id); }}>
        <Each of={entries()} key={(entry) => entry.id}>{(entry) => {
          const toast = () => messages.get(entry().id)!;
          const action = () => toast().action ?? (toast().undo ? { label: t("common.undo"), onPress: toast().undo! } : undefined);
          return <BaseToast transitionStatus={entry().status} swipeDirection={mobile ? "down" : "right"}
            accessibilityLabel={toast().description ? `${toast().message}. ${toast().description}` : toast().message}
            onDismissRequest={() => dismissToast(entry().id)}
            class={`flex-row items-center gap-3 border bg-popover p-3 shadow-md ${mobile ? "rounded-full" : "rounded-(--radius)"} ${toast().kind === "error" ? "border-status-failed" : "border-border"}`}
            style={popupMotionStyle(motionDuration.layout)}
            startingClass={prefersReducedMotion() ? undefined : "opacity-0 translate-y-3"}
            endingClass={prefersReducedMotion() ? undefined : "opacity-0 translate-y-3"}>
            <Icon name={toast().kind === "error" ? "alert-triangle" : toast().kind === "success" ? "check" : "bell"}
              tone={toast().kind === "error" ? "status-failed" : toast().kind === "success" ? "status-ok" : "muted-foreground"} />
            <View class="flex-1 min-w-0 gap-1">
              <Text class="text-popover-foreground" style={{ fontSize: fontSize("sm") }}>{toast().message}</Text>
              <If when={toast().description}><Text class="text-muted-foreground" style={{ fontSize: fontSize("xs") }}>{toast().description}</Text></If>
            </View>
            <If when={action()}>{(current) => <Button label={current().label} size="xs" variant="ghost" disabled={entry().status === "ending"}
              onPress={() => { const callback = current().onPress; dismissToast(entry().id); callback(); }} />}</If>
            <IconButton icon="x" size="xs" accessibilityLabel={t("common.dismiss")} disabled={entry().status === "ending"} onPress={() => dismissToast(entry().id)} />
          </BaseToast>;
        }}</Each>
      </ToastStack>
    </Overlay>
  </If>;
}
