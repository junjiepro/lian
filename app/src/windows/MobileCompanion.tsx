import { cleanup, platform, safeArea, Scroll, signal, Text, View } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { t } from "nsh/i18n";
import {
  BackHandler,
  Haptics,
  isAvailable as isMobileHost,
  TabBar,
} from "nsh/mobile";
import {
  activeBoard,
  allBoards,
  allNodes,
  allTasks,
  cloudSignOut,
  dismissTask,
  failedTasks,
  formatRelativeTime,
  getActionFeedback,
  getActiveBoardId,
  getActiveNodeFilter,
  getCloudStatus,
  getNotificationPermission,
  invokeTaskAction,
  isAlertsEnabled,
  nodeHostname,
  requestWaitingAlertsPermission,
  runningTasks,
  selectBoard,
  selectedTask,
  selectTask,
  setActiveNodeFilter,
  setWaitingAlertsEnabled,
  setWidgetViewLevel,
  syncCloudNow,
  tasksForSelector,
  waitingTasks,
} from "../store/daemon";
import {
  applyLocalePreference,
  getLocalePreference,
  type LocalePreference,
  localeSelectItems,
} from "../store/locale";
import type { TaskItem, ViewLevel, WidgetBinding } from "../store/types";
import { checkUpdatesInteractive } from "../store/updater";
import { Button } from "../ui/Button";
import { Select } from "../ui/Select";
import { StatusBadge, StatusDot } from "../ui/StatusBadge";
import { Toggle } from "../ui/Toggle";
import { TaskBadgeCard, TaskCompactCard, TaskDetailCard } from "../widgets/TaskViews";
import { UpdateBanner } from "../widgets/UpdateBanner";

type MobileTab = "focus" | "boards" | "nodes";

function MobileTaskRow(props: { task: TaskItem }) {
  const host = () => nodeHostname(props.task.node_id) ?? props.task.node_id;
  return (
    <View
      class={`flex-col gap-2.5 rounded-(--radius) border p-3.5 bg-card ${
        props.task.status === "waiting_input"
          ? "border-status-waiting/65"
          : props.task.status === "failed"
            ? "border-status-failed/60"
            : "border-border"
      }`}
    >
      <BaseButton
        onPress={() => selectTask(props.task.id)}
        class="flex-row items-center justify-between gap-2 min-h-11"
      >
        <View class="flex-row items-center gap-2.5 flex-1">
          <StatusDot status={props.task.status} size="md" />
          <View class="flex-col flex-1">
            <Text class="text-sm font-semibold text-foreground line-clamp-1">
              {props.task.title}
            </Text>
            <Text class="text-xs text-muted-foreground line-clamp-1">
              @{host()} · {props.task.source_id} · {formatRelativeTime(props.task.updated_at)}
            </Text>
          </View>
        </View>
        <StatusBadge status={props.task.status} label={props.task.badge} />
      </BaseButton>

      <If when={props.task.summary.length > 0}>
        <Text class="text-xs text-foreground line-clamp-3">{props.task.summary}</Text>
      </If>

      <If when={props.task.actions.length > 0}>
        <View class="flex-row flex-wrap gap-2 pt-1">
          <Each of={props.task.actions} key={(a) => a.id}>
            {(act) => (
              <Button
                label={act().label}
                size="md"
                variant={act().danger ? "danger" : "secondary"}
                onPress={() => invokeTaskAction(props.task.id, act().id)}
              />
            )}
          </Each>
        </View>
      </If>
    </View>
  );
}

function MobileWidgetCard(props: { boardId: string; widget: WidgetBinding }) {
  const matched = () => tasksForSelector(props.widget.selector);
  const title = () =>
    props.widget.title_override ??
    (props.widget.selector.source_ids.join(", ") || props.widget.id);

  const setLevel = (level: ViewLevel) => {
    setWidgetViewLevel(props.boardId, props.widget.id, level);
  };

  return (
    <If when={props.widget.view_level !== "hidden"}>
      <View class="flex-col gap-2.5 rounded-(--radius) border border-border bg-card/50 p-3">
        <View class="flex-row items-center justify-between gap-2">
          <View class="flex-row items-center gap-2 flex-1">
            <Text class="text-sm font-semibold text-foreground line-clamp-1">{title()}</Text>
            <View class="rounded-full bg-muted px-2 py-0.5">
              <Text class="text-xs text-muted-foreground">{matched().length}</Text>
            </View>
          </View>
          <View class="flex-row items-center gap-1">
            <Button
              label={t("view.badge")}
              size="xs"
              variant="ghost"
              selected={props.widget.view_level === "badge"}
              onPress={() => setLevel("badge")}
            />
            <Button
              label={t("view.compact")}
              size="xs"
              variant="ghost"
              selected={props.widget.view_level === "compact"}
              onPress={() => setLevel("compact")}
            />
            <Button
              label={t("view.detail")}
              size="xs"
              variant="ghost"
              selected={props.widget.view_level === "detail"}
              onPress={() => setLevel("detail")}
            />
          </View>
        </View>

        <If
          when={matched().length > 0}
          else={
            <View class="rounded-(--radius) border border-border bg-background/60 py-4 items-center">
              <Text class="text-xs text-muted-foreground">{t("view.no_active_items")}</Text>
            </View>
          }
        >
          <If when={props.widget.view_level === "badge"}>
            <View class="flex-row flex-wrap gap-2">
              <Each of={matched()} key={(item) => item.id}>
                {(task) => <TaskBadgeCard task={task()} />}
              </Each>
            </View>
          </If>
          <If when={props.widget.view_level === "compact"}>
            <View class="flex-col gap-2">
              <Each of={matched()} key={(item) => item.id}>
                {(task) => <TaskCompactCard task={task()} />}
              </Each>
            </View>
          </If>
          <If when={props.widget.view_level === "detail"}>
            <View class="flex-col gap-2.5">
              <Each of={matched()} key={(item) => item.id}>
                {(task) => <TaskDetailCard task={task()} />}
              </Each>
            </View>
          </If>
        </If>
      </View>
    </If>
  );
}

/**
 * M4.3 / M6.1 / M6.2 iOS / Android Companion App.
 * Touch-first 44pt/48dp targets, safe-area aware, native TabBar + Android BackHandler,
 * i18n language selector, update banner, and WaitingInput alerts across synced nodes.
 */
export function MobileCompanion() {
  const activeTab = signal<MobileTab>("focus");
  const insets = () => safeArea();

  // Android hardware / predictive back closes Task Detail before exiting
  if (isMobileHost) {
    const offBack = BackHandler.on("press", () => {
      if (selectedTask()) {
        selectTask(null);
        return true;
      }
      if (activeTab() !== "focus") {
        activeTab.set("focus");
        return true;
      }
      return false;
    });
    cleanup(() => offBack());
  }

  const switchTab = (tab: MobileTab) => {
    if (isMobileHost) {
      try {
        Haptics.selection();
      } catch {
        // ignore
      }
    }
    activeTab.set(tab);
  };

  const tabIndex = () => {
    switch (activeTab()) {
      case "boards":
        return 1;
      case "nodes":
        return 2;
      default:
        return 0;
    }
  };

  const priorityTasks = () => {
    const filter = getActiveNodeFilter();
    return allTasks().filter((item) => filter === "all" || item.node_id === filter);
  };

  const sortedWidgets = () => {
    const b = activeBoard();
    if (!b) return [];
    return [...b.widgets].sort((a, c) => a.sort_order - c.sort_order);
  };

  const waitingBadge = () => {
    const c = waitingTasks().length;
    return c > 0 ? String(c) : null;
  };

  return (
    <View
      class="flex-1 bg-background flex-col"
      style={{
        paddingTop: insets().top,
        paddingLeft: insets().left,
        paddingRight: insets().right,
      }}
    >
      {/* Top Companion Bar */}
      <View class="flex-row items-center justify-between border-b border-border bg-card px-4 py-3">
        <View class="flex-row items-center gap-2">
          <StatusDot
            status={
              waitingTasks().length > 0
                ? "waiting_input"
                : getCloudStatus()?.realtime_connected
                  ? "running"
                  : "idle"
            }
            size="md"
          />
          <Text class="text-base font-semibold text-foreground">{t("app.name")}</Text>
          <If when={waitingTasks().length > 0}>
            <StatusBadge
              status="waiting_input"
              label={t("status.waiting_short", { count: waitingTasks().length })}
            />
          </If>
        </View>

        <View class="flex-row items-center gap-2">
          <Button
            label={t("dashboard.sync")}
            size="sm"
            variant="secondary"
            onPress={() => void syncCloudNow()}
          />
        </View>
      </View>

      {/* Non-blocking Mobile Update Banner */}
      <UpdateBanner />

      {/* Action Feedback */}
      <If when={getActionFeedback()}>
        {(fb) => (
          <View
            class={`border-b px-4 py-2 ${
              fb().ok
                ? "bg-status-ok-soft border-status-ok/35"
                : "bg-status-failed-soft border-status-failed/35"
            }`}
          >
            <Text
              class={`text-xs font-medium ${
                fb().ok ? "text-status-ok" : "text-status-failed"
              }`}
            >
              [{fb().action_id}] {fb().message}
            </Text>
          </View>
        )}
      </If>

      {/* Task Detail Sheet (when a task is selected) */}
      <If
        when={selectedTask()}
        else={
          <Scroll class="flex-1 px-4 py-3">
            {/* TAB 1: FOCUS / PRIORITY INBOX */}
            <If when={activeTab() === "focus"}>
              <View class="flex-col gap-3 pb-4">
                {/* Summary Strip */}
                <View class="flex-row gap-2">
                  <View class="flex-1 rounded-(--radius) border border-border bg-card p-3">
                    <Text class="text-xs text-muted-foreground">{t("mobile.waiting_input")}</Text>
                    <Text class="text-lg font-semibold text-status-waiting">
                      {waitingTasks().length}
                    </Text>
                  </View>
                  <View class="flex-1 rounded-(--radius) border border-border bg-card p-3">
                    <Text class="text-xs text-muted-foreground">{t("mobile.running")}</Text>
                    <Text class="text-lg font-semibold text-status-running">
                      {runningTasks().length}
                    </Text>
                  </View>
                  <View class="flex-1 rounded-(--radius) border border-border bg-card p-3">
                    <Text class="text-xs text-muted-foreground">{t("mobile.failed")}</Text>
                    <Text class="text-lg font-semibold text-status-failed">
                      {failedTasks().length}
                    </Text>
                  </View>
                </View>

                {/* Prompt to enable WaitingInput push alerts if not granted yet */}
                <If when={getNotificationPermission() === "default"}>
                  <View class="flex-col gap-2 rounded-(--radius) border border-status-waiting/50 bg-status-waiting-soft p-3.5">
                    <Text class="text-xs font-semibold text-foreground">
                      {t("mobile.alerts_prompt_title")}
                    </Text>
                    <Text class="text-xs text-muted-foreground">
                      {t("mobile.alerts_prompt_body")}
                    </Text>
                    <Button
                      label={t("mobile.enable_alerts")}
                      size="md"
                      variant="primary"
                      onPress={() => void requestWaitingAlertsPermission()}
                    />
                  </View>
                </If>

                <If
                  when={priorityTasks().length > 0}
                  else={
                    <View class="rounded-(--radius) border border-border bg-card p-6 items-center gap-1">
                      <Text class="text-sm font-medium text-foreground">
                        {t("mobile.all_quiet_title")}
                      </Text>
                      <Text class="text-xs text-muted-foreground">
                        {t("mobile.all_quiet_body")}
                      </Text>
                    </View>
                  }
                >
                  <View class="flex-col gap-2.5">
                    <Each of={priorityTasks()} key={(item) => item.id}>
                      {(task) => <MobileTaskRow task={task()} />}
                    </Each>
                  </View>
                </If>
              </View>
            </If>

            {/* TAB 2: BOARDS */}
            <If when={activeTab() === "boards"}>
              <View class="flex-col gap-3 pb-4">
                <View class="flex-row flex-wrap gap-1.5">
                  <Each of={allBoards()} key={(b) => b.id}>
                    {(b) => (
                      <Button
                        label={b().name}
                        size="sm"
                        variant="secondary"
                        selected={b().id === getActiveBoardId()}
                        onPress={() => selectBoard(b().id)}
                      />
                    )}
                  </Each>
                </View>

                <If when={activeBoard()}>
                  {(board) => (
                    <View class="flex-col gap-3">
                      <Each of={sortedWidgets()} key={(w) => `${board().id}:${w.id}`}>
                        {(w) => <MobileWidgetCard boardId={board().id} widget={w()} />}
                      </Each>
                    </View>
                  )}
                </If>
              </View>
            </If>

            {/* TAB 3: NODES, PUSH ALERTS & PREFERENCES */}
            <If when={activeTab() === "nodes"}>
              <View class="flex-col gap-4 pb-4">
                {/* Push Alerts Card */}
                <View class="flex-col gap-3 rounded-(--radius) border border-border bg-card p-4">
                  <View class="flex-row items-center justify-between">
                    <Text class="text-sm font-semibold text-foreground">
                      {t("mobile.waiting_alerts_title")}
                    </Text>
                    <StatusBadge
                      status={getNotificationPermission() === "granted" ? "succeeded" : "idle"}
                      label={getNotificationPermission()}
                    />
                  </View>
                  <Toggle
                    label={t("mobile.waiting_alerts_toggle")}
                    checked={isAlertsEnabled()}
                    onChange={(checked) => void setWaitingAlertsEnabled(checked)}
                  />
                  <If when={getNotificationPermission() !== "granted"}>
                    <Button
                      label={t("mobile.request_permission")}
                      size="md"
                      variant="primary"
                      onPress={() => void requestWaitingAlertsPermission()}
                    />
                  </If>
                </View>

                {/* Synced Cloud Nodes */}
                <View class="flex-col gap-2">
                  <Text class="text-xs font-semibold text-muted-foreground">
                    {t("mobile.synced_nodes_heading", { count: allNodes().length })}
                  </Text>
                  <If
                    when={allNodes().length > 0}
                    else={
                      <View class="rounded-(--radius) border border-border bg-card p-4">
                        <Text class="text-xs text-muted-foreground">
                          {t("mobile.no_synced_nodes")}
                        </Text>
                      </View>
                    }
                  >
                    <Each of={allNodes()} key={(n) => n.node_id}>
                      {(n) => (
                        <View class="flex-row items-center justify-between gap-2 rounded-(--radius) border border-border bg-card p-3.5">
                          <View class="flex-row items-center gap-2.5 flex-1">
                            <StatusDot status={n().online ? "running" : "failed"} size="md" />
                            <View class="flex-col flex-1">
                              <Text class="text-sm font-semibold text-foreground">
                                {n().hostname}
                              </Text>
                              <Text class="text-xs text-muted-foreground">
                                {n().os}/{n().arch} · v{n().version}
                              </Text>
                            </View>
                          </View>
                          <Button
                            label={
                              getActiveNodeFilter() === n().node_id
                                ? t("nodes.filtered")
                                : t("nodes.filter")
                            }
                            size="sm"
                            variant={
                              getActiveNodeFilter() === n().node_id ? "primary" : "secondary"
                            }
                            onPress={() =>
                              setActiveNodeFilter(
                                getActiveNodeFilter() === n().node_id ? "all" : n().node_id,
                              )
                            }
                          />
                        </View>
                      )}
                    </Each>
                  </If>
                </View>

                {/* Language & Update Preferences */}
                <View class="flex-col gap-3 rounded-(--radius) border border-border bg-card p-4">
                  <Text class="text-xs font-semibold text-muted-foreground">
                    {t("mobile.settings_heading")}
                  </Text>
                  <View class="flex-row items-center justify-between gap-3">
                    <Text class="text-sm font-medium text-foreground">{t("locale.label")}</Text>
                    <Select
                      items={localeSelectItems()}
                      value={getLocalePreference()}
                      accessibilityLabel={t("locale.label")}
                      size="sm"
                      onChange={(v) => {
                        if (v === "system" || v === "en" || v === "zh-CN") {
                          applyLocalePreference(v as LocalePreference);
                        }
                      }}
                    />
                  </View>
                  <Button
                    label={t("updater.check_button")}
                    size="sm"
                    variant="secondary"
                    onPress={() => void checkUpdatesInteractive()}
                  />
                </View>

                {/* Cloud Account & Sign Out */}
                <View class="flex-col gap-2.5 rounded-(--radius) border border-border bg-card p-4">
                  <Text class="text-xs font-semibold text-muted-foreground">
                    {t("cloud.account_heading")}
                  </Text>
                  <Text class="text-sm font-medium text-foreground">
                    {getCloudStatus()?.email ?? t("cloud.signed_in")}
                  </Text>
                  <Text class="text-xs text-muted-foreground line-clamp-1">
                    {getCloudStatus()?.supabase_url ?? ""}
                  </Text>
                  <Text class="text-xs text-muted-foreground">
                    {t("cloud.realtime_status", {
                      status: getCloudStatus()?.realtime_connected
                        ? t("dashboard.live")
                        : t("cloud.polling_fallback"),
                    })}
                  </Text>
                  <Button
                    label={t("cloud.sign_out")}
                    size="md"
                    variant="danger"
                    onPress={() => void cloudSignOut()}
                  />
                </View>
              </View>
            </If>
          </Scroll>
        }
      >
        {(task) => (
          <View class="flex-1 flex-col bg-card">
            <View class="flex-row items-center justify-between border-b border-border px-4 py-3">
              <Button
                label={t("dashboard.back")}
                size="sm"
                variant="ghost"
                onPress={() => selectTask(null)}
              />
              <Text class="text-sm font-semibold text-foreground line-clamp-1">
                {task().title}
              </Text>
              <StatusBadge status={task().status} label={task().badge} />
            </View>
            <Scroll class="flex-1 p-4">
              <View class="flex-col gap-4">
                <If when={task().summary.length > 0}>
                  <View class="rounded-(--radius) bg-muted p-3">
                    <Text class="text-sm text-foreground">{task().summary}</Text>
                  </View>
                </If>

                <View class="flex-row flex-wrap gap-2">
                  <Each of={task().actions} key={(a) => a.id}>
                    {(act) => (
                      <Button
                        label={act().label}
                        size="md"
                        variant={act().danger ? "danger" : "secondary"}
                        onPress={() => invokeTaskAction(task().id, act().id)}
                      />
                    )}
                  </Each>
                  <Button
                    label={t("inspector.dismiss")}
                    size="md"
                    variant="danger"
                    onPress={() => dismissTask(task().id)}
                  />
                </View>

                <If when={task().metrics.length > 0}>
                  <View class="flex-col gap-2 pt-3 border-t border-border">
                    <Text class="text-xs font-semibold text-muted-foreground">
                      {t("inspector.metrics")}
                    </Text>
                    <Each of={task().metrics} key={(m) => m.label}>
                      {(m) => (
                        <View class="flex-row items-center justify-between py-1">
                          <Text class="text-xs text-muted-foreground">{m().label}</Text>
                          <Text class="text-sm font-semibold text-foreground">
                            {m().value}
                            {m().unit ? ` ${m().unit}` : ""}
                          </Text>
                        </View>
                      )}
                    </Each>
                  </View>
                </If>

                <View class="flex-col gap-1 pt-3 border-t border-border">
                  <Text class="text-xs font-semibold text-muted-foreground">
                    {t("inspector.metadata")}
                  </Text>
                  <Text class="text-xs text-muted-foreground">
                    {t("inspector.node", {
                      value: `@${nodeHostname(task().node_id) ?? task().node_id}`,
                    })}
                  </Text>
                  <Text class="text-xs text-muted-foreground">
                    {t("inspector.source", { value: task().source_id })}
                  </Text>
                  <Text class="text-xs text-muted-foreground">
                    {t("inspector.updated", {
                      value: formatRelativeTime(task().updated_at),
                    })}
                  </Text>
                </View>
              </View>
            </Scroll>
          </View>
        )}
      </If>

      {/* Native iOS UITabBar / Android Material 3 Navigation Bar, with responsive fallback */}
      <If
        when={isMobileHost}
        else={
          <View
            class="flex-row items-center justify-around border-t border-border bg-card px-2 py-2"
            style={{ paddingBottom: Math.max(8, insets().bottom) }}
          >
            <Button
              label={
                waitingBadge()
                  ? t("mobile.tab_focus_count", { count: waitingBadge() ?? "0" })
                  : t("mobile.tab_focus")
              }
              size="md"
              variant="ghost"
              selected={activeTab() === "focus"}
              onPress={() => switchTab("focus")}
            />
            <Button
              label={t("mobile.tab_boards")}
              size="md"
              variant="ghost"
              selected={activeTab() === "boards"}
              onPress={() => switchTab("boards")}
            />
            <Button
              label={t("mobile.tab_nodes_count", { count: allNodes().length })}
              size="md"
              variant="ghost"
              selected={activeTab() === "nodes"}
              onPress={() => switchTab("nodes")}
            />
          </View>
        }
      >
        <TabBar
          selectedIndex={tabIndex()}
          onChange={({ index }) => {
            if (index === 1) switchTab("boards");
            else if (index === 2) switchTab("nodes");
            else switchTab("focus");
          }}
          items={[
            {
              title: t("mobile.tab_focus"),
              icon: platform.select({ ios: "bell.badge", android: "android:ic_dialog_alert" }),
              badge: waitingBadge(),
            },
            {
              title: t("mobile.tab_boards"),
              icon: platform.select({ ios: "square.grid.2x2", android: "android:ic_menu_agenda" }),
            },
            {
              title: t("mobile.tab_nodes"),
              icon: platform.select({ ios: "desktopcomputer", android: "android:ic_menu_manage" }),
              badge: allNodes().length > 0 ? String(allNodes().length) : null,
            },
          ]}
        />
      </If>
    </View>
  );
}
