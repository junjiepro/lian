import { Text, View } from "nsh";
import { t } from "nsh/i18n";
import {
  applyUpdateAndRestart,
  dismissUpdateBanner,
  getAvailableUpdate,
  getUpdateDownloadPercent,
  getUpdateNotice,
  getWebNewVersion,
  isUpdateDismissed,
  isUpdateDownloading,
  isUpdateReadyToInstall,
  scheduleUpdateOnQuit,
  startUpdateDownload,
  triggerWebReload,
} from "../store/updater";
import { Button, Icon } from "../ui";

/**
 * Non-intrusive update banner shared across Desktop (nsh/updater download & restart),
 * Mobile (store/release link when `canInstall === false`), and Cloud Web (`app_version` reload).
 */
export function UpdateBanner() {
  const showBanner = () =>
    !isUpdateDismissed() &&
    (Boolean(getAvailableUpdate()) || Boolean(getWebNewVersion()) || Boolean(getUpdateNotice()));

  return (
    <If when={showBanner()}>
      <View class="flex-row flex-wrap items-center gap-3 border-b border-border bg-primary-soft px-4 py-2">
        <Icon name="refresh-cw" size="sm" tone="primary" />
        {/* Native Desktop / Mobile AppUpdate */}
        <If when={getAvailableUpdate()}>
          {(upd) => (
            <>
              <View class="flex-col flex-1">
                <Text class="text-xs font-semibold text-foreground">
                  {isUpdateReadyToInstall()
                    ? t("updater.ready", { version: upd().version })
                    : isUpdateDownloading()
                      ? t("updater.downloading", {
                          version: upd().version,
                          percent: getUpdateDownloadPercent() ?? 0,
                        })
                      : t("updater.available", { version: upd().version })}
                </Text>
                <If when={Boolean(upd().notes)}>
                  <Text class="text-xs text-muted-foreground line-clamp-1">{upd().notes}</Text>
                </If>
              </View>

              <View class="flex-row items-center gap-1.5">
                <If
                  when={upd().canInstall}
                  else={
                    <Button
                      label={t("updater.open_release")}
                      size="xs"
                      variant="primary"
                      onPress={() => void startUpdateDownload()}
                    />
                  }
                >
                  <If
                    when={isUpdateReadyToInstall()}
                    else={
                      <Button
                        label={t("updater.download")}
                        size="xs"
                        variant="primary"
                        disabled={isUpdateDownloading()}
                        onPress={() => void startUpdateDownload()}
                      />
                    }
                  >
                    <Button
                      label={t("updater.install_on_quit")}
                      size="xs"
                      variant="secondary"
                      onPress={() => void scheduleUpdateOnQuit()}
                    />
                    <Button
                      label={t("updater.restart_install")}
                      size="xs"
                      variant="primary"
                      onPress={() => void applyUpdateAndRestart()}
                    />
                  </If>
                </If>
                <Button
                  label={t("updater.dismiss")}
                  size="xs"
                  variant="ghost"
                  onPress={dismissUpdateBanner}
                />
              </View>
            </>
          )}
        </If>

        {/* Cloud Web New Version Banner */}
        <If when={!getAvailableUpdate() && Boolean(getWebNewVersion())}>
          <Text class="text-xs font-semibold text-foreground flex-1">
            {t("updater.web_available", { version: getWebNewVersion() ?? "" })}
          </Text>
          <View class="flex-row items-center gap-1.5">
            <Button
              label={t("updater.reload")}
              size="xs"
              variant="primary"
              onPress={triggerWebReload}
            />
            <Button
              label={t("updater.dismiss")}
              size="xs"
              variant="ghost"
              onPress={dismissUpdateBanner}
            />
          </View>
        </If>

        {/* Informational notice (e.g. "up to date" after manual check) */}
        <If when={!getAvailableUpdate() && !getWebNewVersion() && Boolean(getUpdateNotice())}>
          <Text class="text-xs text-foreground flex-1">{getUpdateNotice()}</Text>
          <Button
            label={t("updater.dismiss")}
            size="xs"
            variant="ghost"
            onPress={dismissUpdateBanner}
          />
        </If>
      </View>
    </If>
  );
}
