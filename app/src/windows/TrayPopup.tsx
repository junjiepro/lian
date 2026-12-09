import { Scroll, Text, View } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { t } from "nsh/i18n";
import {
  allTasks,
  isHudOpen,
  refreshAllSources,
  selectTask,
  setDashboardOpen,
  setTrayPopupOpen,
  toggleHud,
  waitingTasks,
} from "../store/daemon";
import { Button } from "../ui/Button";
import { StatusBadge, StatusDot } from "../ui/StatusBadge";

/** Quick Status Bar / Tray Popover (`Window kind="popup" closeOnBlur closeOnEscape`) */
export function TrayPopup() {
  const recentTasks = () => allTasks().slice(0, 8);

  const openTask = (id: string) => {
    selectTask(id);
    setTrayPopupOpen(false);
    setDashboardOpen(true);
  };

  return (
    <View class="flex-1 flex-col bg-popover border border-border rounded-(--radius)">
      <View class="flex-row items-center justify-between border-b border-border px-3.5 py-2.5">
        <View class="flex-row items-center gap-2">
          <Text class="text-sm font-semibold text-popover-foreground">{t("app.name")}</Text>
          <If when={waitingTasks().length > 0}>
            <StatusBadge
              status="waiting_input"
              label={t("status.waiting_short", { count: waitingTasks().length })}
            />
          </If>
        </View>
        <Button
          label={t("dashboard.refresh")}
          size="xs"
          variant="ghost"
          onPress={refreshAllSources}
        />
      </View>

      <Scroll class="flex-1 p-2.5">
        <If
          when={recentTasks().length > 0}
          else={
            <View class="py-6 items-center">
              <Text class="text-xs text-muted-foreground">{t("tray.no_tasks")}</Text>
            </View>
          }
        >
          <View class="flex-col gap-1.5">
            <Each of={recentTasks()} key={(item) => item.id}>
              {(task) => (
                <BaseButton
                  onPress={() => openTask(task().id)}
                  class="flex-row items-center justify-between gap-2 rounded-(--radius) px-2.5 py-2 hover:bg-accent/60"
                >
                  <View class="flex-row items-center gap-2 flex-1">
                    <StatusDot status={task().status} />
                    <View class="flex-col flex-1">
                      <Text class="text-xs font-medium text-popover-foreground line-clamp-1">
                        {task().title}
                      </Text>
                      <Text class="text-xs text-muted-foreground line-clamp-1">
                        {task().summary}
                      </Text>
                    </View>
                  </View>
                  <StatusBadge status={task().status} label={task().badge} />
                </BaseButton>
              )}
            </Each>
          </View>
        </If>
      </Scroll>

      <View class="flex-row items-center justify-between border-t border-border px-3 py-2 gap-2">
        <Button
          label={isHudOpen() ? t("tray.hide_float_hud") : t("tray.show_float_hud")}
          size="xs"
          variant="secondary"
          onPress={() => {
            toggleHud();
            setTrayPopupOpen(false);
          }}
        />
        <Button
          label={t("tray.open_dashboard")}
          size="xs"
          variant="primary"
          onPress={() => {
            setTrayPopupOpen(false);
            setDashboardOpen(true);
          }}
        />
      </View>
    </View>
  );
}
