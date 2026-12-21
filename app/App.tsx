import { cleanup, effect, lifecycle, mount, platform, Text, untracked, View } from "nsh";
import {
  Application,
  GlobalShortcut,
  isAvailable as isDesktop,
  Tray,
  Window,
  type CloseReason,
} from "nsh/desktop";
import { t } from "nsh/i18n";
import { Head } from "nsh/web";
import {
  activePanel,
  ensureConnected,
  getDaemonHost,
  getDaemonToken,
  isSmartSetupAvailable,
  maybeOpenOnboarding,
  focusNextWaiting,
  isCloudAuthenticated,
  isCloudMode,
  isCloudRestoring,
  isDashboardOpen,
  isHudOpen,
  isMobileTarget,
  isTrayPopupOpen,
  isWebModeDetecting,
  isWebModeUnknown,
  webDiscoveryOrigin,
  retryWebBoot,
  switchToCloudAuth,
  refreshAllSources,
  runningCount,
  setClockActive,
  setWsTier,
  setDaemonHostAndReconnect,
  setDashboardOpen,
  setHudOpen,
  setTrayPopupOpen,
  toggleHud,
  waitingCount,
} from "./src/store/daemon";
import { currentBcp47Locale } from "./src/store/locale";
import { checkUpdatesInteractive } from "./src/store/updater";
import { CloudAuthScreen } from "./src/windows/CloudAuthScreen";
import { Dashboard, dashboardDetailVisible, inspectorTelemetryExpanded } from "./src/windows/Dashboard";
import { Button, Icon, pushToast } from "./src/ui";
import { FloatingHud } from "./src/windows/FloatingHud";
import { MobileCompanion } from "./src/windows/MobileCompanion";
import { TrayPopup } from "./src/windows/TrayPopup";
import { TerminalDashboard, terminalDetailVisible } from "./src/windows/TerminalDashboard";

function useLocalOnboarding() {
  effect(() => {
    getDaemonHost(); getDaemonToken();
    if (isSmartSetupAvailable()) untracked(() => { void maybeOpenOnboarding(); });
  });
}

function useSurfaceDemand(desktop: boolean) {
  effect(() => {
    const dashboard = lifecycle() !== "background" && (desktop ? isDashboardOpen()
      : !isWebModeDetecting() && !isWebModeUnknown() && (!isCloudMode() || !isCloudRestoring() && isCloudAuthenticated()));
    const visible = dashboard || lifecycle() !== "background" && (isHudOpen() || isTrayPopupOpen());
    setClockActive(visible);
    const detail = dashboard && (activePanel() === "inspector" && inspectorTelemetryExpanded()
      || dashboardDetailVisible() || terminalDetailVisible());
    setWsTier(detail ? "detail" : visible ? "compact" : "badge");
  });
  cleanup(() => setClockActive(false));
}

function DesktopShell() {
  ensureConnected();
  useSurfaceDemand(true);
  useLocalOnboarding();
  Application.setQuitMode("explicit");
  const openDashboard = () => {
    setDashboardOpen(true);
    Window.get("main")?.focus();
  };
  cleanup(Application.on("reopen", openDashboard));
  cleanup(Application.on("secondInstance", ({ args }) => {
    const endpoint = args.find((arg) => arg.startsWith("lian-daemon-url="));
    if (endpoint) setDaemonHostAndReconnect(endpoint.slice("lian-daemon-url=".length));
    openDashboard();
  }));
  // Windows maps an external WM_CLOSE (e.g. graceful taskkill /PID without /F)
  // to CloseReason::System. User close presses keep hiding windows; a system
  // close request ends the explicit-quit app instead of leaving it headless.
  const quitOnSystemClose = ({ reason }: { reason: CloseReason }) => {
    if (reason === "system" && platform.os === "windows") Application.quit();
  };

  // Global shortcut: Ctrl+Alt+L toggles the lightweight floating HUD
  GlobalShortcut.register("ctrl+alt+l", () => {
    toggleHud();
  }).catch(() => {
    // Portal/compositor may decline global shortcuts; HUD stays accessible via Tray & Dashboard
  });

  GlobalShortcut.register("ctrl+alt+n", () => {
    void focusNextWaiting().catch((error) => pushToast({ message: String(error), kind: "error" }));
  }).catch(() => {
    // Deep Focus remains available from Command Palette if the OS declines it.
  });

  // Scalar subscriptions: summary/telemetry updates never rebuild the native tray.
  effect(() => {
    const waiting = waitingCount();
    const running = runningCount();
    const hudVisible = isHudOpen();

    const summaryText =
      waiting > 0
        ? t("tray.tooltip_waiting", { waiting, running })
        : running > 0
          ? t("tray.tooltip_running", { running })
          : t("tray.tooltip_idle");

    Tray.set({
      tooltip: summaryText,
      title:
        waiting > 0
          ? [{ text: ` !${waiting}` }]
          : running > 0
            ? [{ text: ` ${running}` }]
            : [{ text: "" }],
      onClick: () => {
        setTrayPopupOpen(!isTrayPopupOpen());
      },
      menu: [
        {
          label: t("tray.open_dashboard"),
          onSelect: openDashboard,
        },
        {
          label: hudVisible ? t("tray.hide_hud") : t("tray.show_hud"),
          shortcut: "ctrl+alt+l",
          onSelect: () => toggleHud(),
        },
        {
          label: t("tray.refresh_all"),
          onSelect: () => refreshAllSources(),
        },
        {
          label: t("tray.check_updates"),
          onSelect: () => {
            openDashboard();
            void checkUpdatesInteractive();
          },
        },
        { type: "separator" },
        {
          label: t("tray.quit"),
          role: "quit",
          onSelect: () => Application.quit(),
        },
      ],
    });
  });

  cleanup(() => {
    GlobalShortcut.unregisterAll();
    Tray.set(null);
  });

  return (
    <>
      {/* 1. Standalone Multi-Board Dashboard */}
      <Window
        id="main"
        ref={(window) => window.focus()}
        kind="normal"
        title={t("app.name")}
        titleBar={{ style: "hidden", height: 38 }}
        open={isDashboardOpen()}
        closeOnPress={false}
        onClosePress={({ reason }) => {
          if (reason === "system" && platform.os === "windows") {
            Application.quit();
            return;
          }
          setDashboardOpen(false);
        }}
        onOpenChange={({ open }) => setDashboardOpen(open)}
        defaultSize={{ width: 1120, height: 740 }}
        minSize={{ width: 720, height: 480 }}
        restoreBounds
      >
        <Dashboard />
      </Window>

      {/* 2. Lightweight Always-On-Top Floating HUD (beside Orca & terminals) */}
      <Window
        id="hud"
        kind="panel"
        title={t("hud.title")}
        open={isHudOpen()}
        onClosePress={quitOnSystemClose}
        onOpenChange={({ open }) => setHudOpen(open)}
        level="floating"
        activate={false}
        taskbar={false}
        frame="none"
        backdrop="hud"
        defaultSize={{ width: 148, height: 30 }}
        minSize={{ width: 148, height: 30 }}
      >
        <If when={isHudOpen()}><FloatingHud /></If>
      </Window>

      {/* 3. System Tray Quick Popup */}
      <Window
        id="tray-popup"
        kind="popup"
        title={t("app.name")}
        open={isTrayPopupOpen()}
        onClosePress={quitOnSystemClose}
        onOpenChange={({ open }) => setTrayPopupOpen(open)}
        closeOnBlur
        closeOnEscape
        frame="none"
        backdrop="popover"
        defaultSize={{ width: 360, height: 420 }}
      >
        <If when={isTrayPopupOpen()}><TrayPopup /></If>
      </Window>
    </>
  );
}

/** Cold-open recovery stays on the attempted origin until the user explicitly chooses Cloud. */
function WebDiscoveryRecovery() {
  return <View class="flex-1 items-center justify-center bg-background px-4 py-6">
    <View class="w-full max-w-md gap-4 rounded-(--radius) border border-border bg-card p-6">
      <Icon name="server" tone="muted-foreground" />
      <Text role="header" class="text-lg font-semibold text-foreground">{t("cloud.discovery_failed_title")}</Text>
      <Text class="text-base text-muted-foreground">{t("cloud.discovery_failed_body", { origin: webDiscoveryOrigin() })}</Text>
      <Button label={t("cloud.retry_local")} icon="refresh-cw" onPress={retryWebBoot} />
      <Button label={t("cloud.use_cloud_signin")} icon="cloud" variant="ghost" onPress={switchToCloudAuth} />
    </View>
  </View>;
}

/**
 * Single-surface shell for Dual-Mode Web (Local zero-login OR Cloud mandatory-login),
 * and Mobile (iOS/Android companion).
 */
function UniversalShell() {
  ensureConnected();
  useSurfaceDemand(false);
  useLocalOnboarding();

  return (
    <>
      <Head
        title={t("app.head_title")}
        description={t("app.head_description")}
        lang={currentBcp47Locale() ?? "en"}
      />
      <If
        when={!isWebModeDetecting()}
        else={
          <View class="flex-1 items-center justify-center bg-background">
            <Text class="text-sm text-muted-foreground">{t("app.detecting_mode")}</Text>
          </View>
        }
      >
        <If when={isWebModeUnknown()} else={<If when={isCloudMode()} else={<Dashboard />}>
          <If
            when={!isCloudRestoring()}
            else={
              <View class="flex-1 items-center justify-center bg-background">
                <Text class="text-sm text-muted-foreground">{t("app.restoring_session")}</Text>
              </View>
            }
          >
            <If when={isCloudAuthenticated()} else={<CloudAuthScreen />}>
              <If when={isMobileTarget} else={<Dashboard />}>
                <MobileCompanion />
              </If>
            </If>
          </If>
        </If>}>
          <WebDiscoveryRecovery />
        </If>
      </If>
    </>
  );
}

function TerminalShell() {
  ensureConnected();
  useSurfaceDemand(false);
  return <TerminalDashboard />;
}

function App() {
  if (platform.idiom === "terminal") return <TerminalShell />;
  return isDesktop ? <DesktopShell /> : <UniversalShell />;
}

mount(App);
