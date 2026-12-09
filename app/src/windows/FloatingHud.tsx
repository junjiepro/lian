import { Scroll, Text, View } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { t } from "nsh/i18n";
import {
  allTasks,
  isConnected,
  runningTasks,
  selectTask,
  setDashboardOpen,
  setHudOpen,
  waitingTasks,
} from "../store/daemon";
import { Button } from "../ui/Button";
import { StatusBadge, StatusDot, statusTextClass } from "../ui/StatusBadge";

/**
 * Lightweight Always-On-Top Floating HUD (`Window kind="panel" level="floating" activate={false}`).
 * Designed to sit cleanly beside Orca & terminals without stealing keyboard focus.
 */
export function FloatingHud() {
  const priorityTasks = () =>
    allTasks()
      .filter(
        (t) =>
          t.status === "waiting_input" ||
          t.status === "running" ||
          t.status === "failed",
      )
      .slice(0, 6);

  const focusInDashboard = (id: string) => {
    selectTask(id);
    setDashboardOpen(true);
  };

  return (
    <View class="flex-1 flex-col bg-card border border-border rounded-(--radius)">
      {/* Compact HUD Header */}
      <View class="flex-row items-center justify-between gap-2 border-b border-border px-3 py-2">
        <View class="flex-row items-center gap-2">
          <StatusDot
            status={
              waitingTasks().length > 0
                ? "waiting_input"
                : isConnected()
                  ? "running"
                  : "failed"
            }
            size="md"
          />
          <Text class="text-xs font-semibold text-foreground">{t("hud.title")}</Text>
          <If when={waitingTasks().length > 0}>
            <StatusBadge status="waiting_input" label={`${waitingTasks().length}`} />
          </If>
          <If when={runningTasks().length > 0}>
            <StatusBadge status="running" label={`${runningTasks().length}`} />
          </If>
        </View>

        <View class="flex-row items-center gap-1">
          <Button
            label={t("hud.board")}
            size="xs"
            variant="ghost"
            onPress={() => setDashboardOpen(true)}
          />
          <Button
            label={t("hud.hide")}
            size="xs"
            variant="ghost"
            onPress={() => setHudOpen(false)}
          />
        </View>
      </View>

      {/* Live Priority Feed */}
      <Scroll class="flex-1 p-2">
        <If
          when={priorityTasks().length > 0}
          else={
            <View class="py-4 items-center">
              <Text class="text-xs text-muted-foreground">{t("hud.all_quiet")}</Text>
            </View>
          }
        >
          <View class="flex-col gap-1.5">
            <Each of={priorityTasks()} key={(item) => item.id}>
              {(task) => (
                <BaseButton
                  onPress={() => focusInDashboard(task().id)}
                  class={`flex-row items-center justify-between gap-2 rounded-(--radius) border px-2.5 py-1.5 bg-background hover:bg-accent/50 ${
                    task().status === "waiting_input"
                      ? "border-status-waiting/60"
                      : "border-border"
                  }`}
                >
                  <View class="flex-row items-center gap-2 flex-1">
                    <StatusDot status={task().status} />
                    <View class="flex-col flex-1">
                      <Text class="text-xs font-medium text-foreground line-clamp-1">
                        {task().title}
                      </Text>
                      <Text class="text-xs text-muted-foreground line-clamp-1">
                        {task().summary}
                      </Text>
                    </View>
                  </View>
                  <Text class={`text-xs font-semibold ${statusTextClass(task().status)}`}>
                    {task().badge}
                  </Text>
                </BaseButton>
              )}
            </Each>
          </View>
        </If>
      </Scroll>
    </View>
  );
}
