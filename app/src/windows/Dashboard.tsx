import { effect, platform, Scroll, signal, Text, View } from "nsh";
import { Input } from "nsh/base";
import { isAvailable as isDesktop } from "nsh/desktop";
import { t } from "nsh/i18n";
import { SUPABASE_URL_PLACEHOLDER } from "../store/cloud";
import {
  activeBoard,
  addCliSource,
  addPeer,
  allBoards,
  allNodes,
  allPeers,
  allPlugins,
  allSources,
  clearRemoteBoardsView,
  cloudSignOut,
  daemonCloudAuth,
  daemonCloudLogout,
  daemonCloudSync,
  discoverCloudProject,
  dismissTask,
  failedTasks,
  formatRelativeTime,
  getActionFeedback,
  getActiveBoardId,
  getActiveNodeFilter,
  getCloudAuthError,
  getCloudProjectConfig,
  getCloudStatus,
  getDaemonHost,
  getLastError,
  getNode,
  getNotificationPermission,
  getPairInfo,
  getRemoteBoards,
  getRemoteBoardsNodeId,
  inspectNodeBoards,
  invokeTaskAction,
  isAlertsEnabled,
  isCloudAuthLoading,
  isCloudDiscoverLoading,
  isCloudMode,
  isCloudPanelOpen,
  isConnected,
  isHudOpen,
  isNodesPanelOpen,
  isSourcesPanelOpen,
  isWebLocalMode,
  nodeHostname,
  refreshAllSources,
  removePeer,
  requestWaitingAlertsPermission,
  runningTasks,
  selectBoard,
  selectedTask,
  selectTask,
  setActiveNodeFilter,
  setCloudPanelOpen,
  setNodesPanelOpen,
  setSourcesPanelOpen,
  setWaitingAlertsEnabled,
  setWidgetViewLevel,
  syncCloudNow,
  tasksForSelector,
  toggleHud,
  togglePluginEnabled,
  toggleSourceEnabled,
  triggerRefresh,
  waitingTasks,
} from "../store/daemon";
import {
  applyLocalePreference,
  getLocalePreference,
  type LocalePreference,
  localeSelectItems,
} from "../store/locale";
import type { ViewLevel, WidgetBinding } from "../store/types";
import { BoardTabs } from "../ui/BoardTabs";
import { Button, LinkButton } from "../ui/Button";
import { Select } from "../ui/Select";
import { StatusBadge, StatusDot } from "../ui/StatusBadge";
import { TextField } from "../ui/TextField";
import { Toggle } from "../ui/Toggle";
import { TaskBadgeCard, TaskCompactCard, TaskDetailCard } from "../widgets/TaskViews";
import { UpdateBanner } from "../widgets/UpdateBanner";

function WidgetSection(props: { boardId: string; widget: WidgetBinding }) {
  const matched = () => tasksForSelector(props.widget.selector);
  const title = () =>
    props.widget.title_override ??
    (props.widget.selector.source_ids.join(", ") || props.widget.id);

  const cycleLevel = (level: ViewLevel) => {
    setWidgetViewLevel(props.boardId, props.widget.id, level);
  };

  return (
    <If when={props.widget.view_level !== "hidden"}>
      <View class="flex-col gap-2.5 rounded-(--radius) border border-border bg-background/50 p-3.5">
        <View class="flex-row items-center justify-between gap-2">
          <View class="flex-row items-center gap-2">
            <Text class="text-sm font-semibold text-foreground">{title()}</Text>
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
              onPress={() => cycleLevel("badge")}
            />
            <Button
              label={t("view.compact")}
              size="xs"
              variant="ghost"
              selected={props.widget.view_level === "compact"}
              onPress={() => cycleLevel("compact")}
            />
            <Button
              label={t("view.detail")}
              size="xs"
              variant="ghost"
              selected={props.widget.view_level === "detail"}
              onPress={() => cycleLevel("detail")}
            />
          </View>
        </View>

        <If
          when={matched().length > 0}
          else={
            <View class="rounded-(--radius) border border-border bg-card/50 px-3 py-4 items-center">
              <Text class="text-xs text-muted-foreground">{t("view.no_widget_items")}</Text>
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

function TaskInspector() {
  return (
    <If when={selectedTask()}>
      {(task) => (
        <View class="w-80 border-l border-border bg-card flex-col">
          <View class="flex-row items-center justify-between border-b border-border px-4 py-3">
            <Text class="text-sm font-semibold text-foreground">{t("inspector.title")}</Text>
            <Button
              label={t("dashboard.close")}
              size="xs"
              variant="ghost"
              onPress={() => selectTask(null)}
            />
          </View>
          <Scroll class="flex-1 p-4">
            <View class="flex-col gap-3">
              <View class="flex-col gap-1">
                <Text class="text-base font-semibold text-foreground">{task().title}</Text>
                <View class="flex-row items-center gap-2">
                  <StatusBadge status={task().status} label={task().badge} />
                  <Text class="text-xs text-muted-foreground">
                    {formatRelativeTime(task().updated_at)}
                  </Text>
                </View>
              </View>

              <If when={task().summary.length > 0}>
                <View class="rounded-(--radius) bg-muted p-2.5">
                  <Text class="text-xs text-foreground">{task().summary}</Text>
                </View>
              </If>

              <View class="flex-row flex-wrap gap-1.5">
                <Each of={task().actions} key={(a) => a.id}>
                  {(act) => (
                    <Button
                      label={act().label}
                      size="xs"
                      variant={act().danger ? "danger" : "secondary"}
                      onPress={() => invokeTaskAction(task().id, act().id)}
                    />
                  )}
                </Each>
                <Button
                  label={t("inspector.refresh_source")}
                  size="xs"
                  variant="ghost"
                  onPress={() => triggerRefresh(task().source_id)}
                />
                <Button
                  label={t("inspector.dismiss")}
                  size="xs"
                  variant="danger"
                  onPress={() => dismissTask(task().id)}
                />
              </View>

              <View class="flex-col gap-1 pt-2 border-t border-border">
                <Text class="text-xs font-semibold text-muted-foreground">
                  {t("inspector.metadata")}
                </Text>
                <Text class="text-xs text-muted-foreground">
                  {t("inspector.id", { value: task().id })}
                </Text>
                <Text class="text-xs text-muted-foreground">
                  {t("inspector.node", {
                    value: nodeHostname(task().node_id) ?? task().node_id,
                  })}
                </Text>
                <Text class="text-xs text-muted-foreground">
                  {t("inspector.source", { value: task().source_id })}
                </Text>
                <Text class="text-xs text-muted-foreground">
                  {t("inspector.kind", { value: task().kind })}
                </Text>
                <If when={Boolean(task().parent_id)}>
                  <Text class="text-xs text-muted-foreground">
                    {t("inspector.parent", { value: task().parent_id ?? "" })}
                  </Text>
                </If>
              </View>

              <If when={task().metrics.length > 0}>
                <View class="flex-col gap-1.5 pt-2 border-t border-border">
                  <Text class="text-xs font-semibold text-muted-foreground">
                    {t("inspector.metrics")}
                  </Text>
                  <Each of={task().metrics} key={(m) => m.label}>
                    {(m) => (
                      <View class="flex-row items-center justify-between">
                        <Text class="text-xs text-muted-foreground">{m().label}</Text>
                        <Text class="text-xs font-semibold text-foreground">
                          {m().value}
                          {m().unit ? ` ${m().unit}` : ""}
                        </Text>
                      </View>
                    )}
                  </Each>
                </View>
              </If>

              <If when={Boolean(task().raw)}>
                <View class="flex-col gap-1 pt-2 border-t border-border">
                  <Text class="text-xs font-semibold text-muted-foreground">
                    {t("inspector.raw_output")}
                  </Text>
                  <View class="rounded-(--radius) bg-muted p-2">
                    <Text class="text-xs text-muted-foreground">{task().raw}</Text>
                  </View>
                </View>
              </If>
            </View>
          </Scroll>
        </View>
      )}
    </If>
  );
}

function SourcesDrawer() {
  const newId = signal("");
  const newName = signal("");
  const newCmd = signal("");

  const submitNewSource = () => {
    addCliSource(newId(), newName(), newCmd());
    newId.set("");
    newName.set("");
    newCmd.set("");
  };

  return (
    <If when={isSourcesPanelOpen()}>
      <View class="w-80 border-l border-border bg-card flex-col">
        <View class="flex-row items-center justify-between border-b border-border px-4 py-3">
          <Text class="text-sm font-semibold text-foreground">{t("sources.title")}</Text>
          <Button
            label={t("dashboard.close")}
            size="xs"
            variant="ghost"
            onPress={() => setSourcesPanelOpen(false)}
          />
        </View>
        <Scroll class="flex-1 p-3.5">
          <View class="flex-col gap-3">
            {/* M2: L1 & L2 Plugins */}
            <If when={allPlugins().length > 0}>
              <View class="flex-col gap-2">
                <Text class="text-xs font-semibold text-muted-foreground">
                  {t("sources.plugins_heading")}
                </Text>
                <Each of={allPlugins()} key={(p) => p.id}>
                  {(plugin) => (
                    <View class="flex-col gap-1 rounded-(--radius) border border-border bg-background p-2.5">
                      <View class="flex-row items-center justify-between gap-2">
                        <View class="flex-col flex-1">
                          <Text class="text-xs font-semibold text-foreground">{plugin().name}</Text>
                          <Text class="text-xs text-muted-foreground">
                            {plugin().kind} · v{plugin().version}
                            {plugin().running ? " · live" : ""}
                          </Text>
                        </View>
                        <Button
                          label={plugin().enabled ? t("sources.on") : t("sources.off")}
                          size="xs"
                          variant={plugin().enabled ? "primary" : "secondary"}
                          onPress={() => togglePluginEnabled(plugin().id, !plugin().enabled)}
                        />
                      </View>
                    </View>
                  )}
                </Each>
              </View>
            </If>

            {/* Built-in & CLI Sources */}
            <View class="flex-col gap-2">
              <Text class="text-xs font-semibold text-muted-foreground">
                {t("sources.collectors_heading")}
              </Text>
              <Each of={allSources()} key={(s) => s.id}>
                {(src) => (
                  <View class="flex-col gap-1.5 rounded-(--radius) border border-border bg-background p-2.5">
                    <View class="flex-row items-center justify-between gap-2">
                      <View class="flex-col flex-1">
                        <Text class="text-xs font-semibold text-foreground">{src().name}</Text>
                        <Text class="text-xs text-muted-foreground">
                          {src().id} · {src().interval_ms / 1000}s
                        </Text>
                      </View>
                      <View class="flex-row items-center gap-1">
                        <Button
                          label={t("sources.run")}
                          size="xs"
                          variant="ghost"
                          onPress={() => triggerRefresh(src().id)}
                        />
                        <Button
                          label={src().enabled ? t("sources.on") : t("sources.off")}
                          size="xs"
                          variant={src().enabled ? "primary" : "secondary"}
                          onPress={() => toggleSourceEnabled(src().id)}
                        />
                      </View>
                    </View>
                  </View>
                )}
              </Each>
            </View>

            <View class="flex-col gap-2 pt-3 border-t border-border">
              <Text class="text-xs font-semibold text-muted-foreground">
                {t("sources.add_cli_heading")}
              </Text>
              <Input
                value={newId()}
                onChange={({ value }) => newId.set(value)}
                placeholder={t("sources.id_placeholder")}
                class="rounded-(--radius) border border-input bg-background px-2.5 py-1.5 text-xs text-foreground"
              />
              <Input
                value={newName()}
                onChange={({ value }) => newName.set(value)}
                placeholder={t("sources.name_placeholder")}
                class="rounded-(--radius) border border-input bg-background px-2.5 py-1.5 text-xs text-foreground"
              />
              <Input
                value={newCmd()}
                onChange={({ value }) => newCmd.set(value)}
                onSubmit={submitNewSource}
                placeholder={t("sources.cmd_placeholder")}
                class="rounded-(--radius) border border-input bg-background px-2.5 py-1.5 text-xs text-foreground"
              />
              <Button
                label={t("sources.add_button")}
                variant="primary"
                size="sm"
                disabled={!newId().trim() || !newName().trim() || !newCmd().trim()}
                onPress={submitNewSource}
              />
            </View>
          </View>
        </Scroll>
      </View>
    </If>
  );
}

function NodesDrawer() {
  const peerName = signal("");
  const peerAddress = signal("");
  const peerCode = signal("");
  const peerSsh = signal("");

  const submitPeer = () => {
    addPeer(peerName(), peerAddress(), peerCode(), peerSsh());
    peerName.set("");
    peerAddress.set("");
    peerCode.set("");
    peerSsh.set("");
  };

  return (
    <If when={isNodesPanelOpen()}>
      <View class="w-80 border-l border-border bg-card flex-col">
        <View class="flex-row items-center justify-between border-b border-border px-4 py-3">
          <Text class="text-sm font-semibold text-foreground">{t("nodes.title")}</Text>
          <Button
            label={t("dashboard.close")}
            size="xs"
            variant="ghost"
            onPress={() => setNodesPanelOpen(false)}
          />
        </View>
        <Scroll class="flex-1 p-3.5">
          <View class="flex-col gap-3">
            {/* Local Pairing Identity (local daemon mode only) */}
            <If when={!isCloudMode() && Boolean(getPairInfo())}>
              <View class="flex-col gap-1 rounded-(--radius) border border-border bg-background p-2.5">
                <Text class="text-xs font-semibold text-muted-foreground">
                  {t("nodes.pairing_heading")}
                </Text>
                <Text class="text-xs text-foreground">
                  {t("nodes.pair_code", { value: getPairInfo()?.pair_code ?? "" })}
                </Text>
                <Text class="text-xs text-muted-foreground line-clamp-1">
                  {t("nodes.addr", { value: getPairInfo()?.listen_addr ?? "" })}
                </Text>
                <Text class="text-xs text-muted-foreground line-clamp-1">
                  {t("nodes.key", {
                    value: (getPairInfo()?.public_key ?? "").slice(0, 20),
                  })}
                </Text>
              </View>
            </If>

            {/* Active Mesh Nodes */}
            <View class="flex-col gap-2">
              <Text class="text-xs font-semibold text-muted-foreground">
                {t("nodes.connected_heading", { count: allNodes().length })}
              </Text>
              <Each of={allNodes()} key={(n) => n.node_id}>
                {(n) => (
                  <View class="flex-col gap-1.5 rounded-(--radius) border border-border bg-background p-2.5">
                    <View class="flex-row items-center justify-between gap-2">
                      <View class="flex-row items-center gap-1.5 flex-1">
                        <StatusDot status={n().online ? "running" : "failed"} />
                        <Text class="text-xs font-semibold text-foreground line-clamp-1">
                          {n().hostname}
                        </Text>
                      </View>
                      <Text class="text-xs text-muted-foreground">
                        {n().is_local ? t("nodes.local") : (n().permission ?? "read")}
                      </Text>
                    </View>
                    <View class="flex-row items-center gap-1.5">
                      <Button
                        label={
                          getActiveNodeFilter() === n().node_id
                            ? t("nodes.filtered")
                            : t("nodes.filter")
                        }
                        size="xs"
                        variant={getActiveNodeFilter() === n().node_id ? "primary" : "secondary"}
                        onPress={() =>
                          setActiveNodeFilter(
                            getActiveNodeFilter() === n().node_id ? "all" : n().node_id,
                          )
                        }
                      />
                      <Button
                        label={t("nodes.boards")}
                        size="xs"
                        variant="ghost"
                        onPress={() => void inspectNodeBoards(n().node_id)}
                      />
                    </View>
                  </View>
                )}
              </Each>
            </View>

            {/* Remote Board Viewer */}
            <If when={Boolean(getRemoteBoardsNodeId())}>
              <View class="flex-col gap-1.5 rounded-(--radius) border border-primary/40 bg-background p-2.5">
                <View class="flex-row items-center justify-between">
                  <Text class="text-xs font-semibold text-foreground">
                    {t("nodes.remote_boards", {
                      host: nodeHostname(getRemoteBoardsNodeId() ?? "") ?? "node",
                    })}
                  </Text>
                  <Button label="×" size="xs" variant="ghost" onPress={clearRemoteBoardsView} />
                </View>
                <Each of={getRemoteBoards()} key={(b) => b.id}>
                  {(rb) => (
                    <View class="flex-row items-center justify-between py-0.5">
                      <Text class="text-xs text-foreground">{rb().name}</Text>
                      <Text class="text-xs text-muted-foreground">
                        {t("nodes.widgets_count", { count: rb().widgets.length })}
                      </Text>
                    </View>
                  )}
                </Each>
              </View>
            </If>

            {/* Configured Outbound Peers */}
            <If when={allPeers().length > 0}>
              <View class="flex-col gap-1.5 pt-2 border-t border-border">
                <Text class="text-xs font-semibold text-muted-foreground">
                  {t("nodes.configured_peers")}
                </Text>
                <Each of={allPeers()} key={(p) => p.id}>
                  {(p) => (
                    <View class="flex-row items-center justify-between rounded-(--radius) border border-border bg-background px-2.5 py-2">
                      <View class="flex-col flex-1">
                        <Text class="text-xs font-semibold text-foreground">{p().name}</Text>
                        <Text class="text-xs text-muted-foreground line-clamp-1">
                          {p().transport === "ssh_tunnel"
                            ? `ssh://${p().ssh_target}`
                            : p().address}
                        </Text>
                      </View>
                      <Button
                        label={t("nodes.remove")}
                        size="xs"
                        variant="danger"
                        onPress={() => removePeer(p().id)}
                      />
                    </View>
                  )}
                </Each>
              </View>
            </If>

            {/* Add Peer Form (local daemon mode only) */}
            <If when={!isCloudMode()}>
              <View class="flex-col gap-2 pt-3 border-t border-border">
                <Text class="text-xs font-semibold text-muted-foreground">
                  {t("nodes.pair_new_heading")}
                </Text>
                <Input
                  value={peerName()}
                  onChange={({ value }) => peerName.set(value)}
                  placeholder={t("nodes.peer_name_placeholder")}
                  class="rounded-(--radius) border border-input bg-background px-2.5 py-1.5 text-xs text-foreground"
                />
                <Input
                  value={peerAddress()}
                  onChange={({ value }) => peerAddress.set(value)}
                  placeholder={t("nodes.peer_url_placeholder")}
                  class="rounded-(--radius) border border-input bg-background px-2.5 py-1.5 text-xs text-foreground"
                />
                <Input
                  value={peerSsh()}
                  onChange={({ value }) => peerSsh.set(value)}
                  placeholder={t("nodes.peer_ssh_placeholder")}
                  class="rounded-(--radius) border border-input bg-background px-2.5 py-1.5 text-xs text-foreground"
                />
                <Input
                  value={peerCode()}
                  onChange={({ value }) => peerCode.set(value)}
                  onSubmit={submitPeer}
                  placeholder={t("nodes.peer_code_placeholder")}
                  class="rounded-(--radius) border border-input bg-background px-2.5 py-1.5 text-xs text-foreground"
                />
                <Button
                  label={t("nodes.connect_peer")}
                  variant="primary"
                  size="sm"
                  disabled={!peerName().trim() || (!peerAddress().trim() && !peerSsh().trim())}
                  onPress={submitPeer}
                />
              </View>
            </If>
          </View>
        </Scroll>
      </View>
    </If>
  );
}

function CloudDrawer() {
  const authMode = signal<"login" | "signup">("login");
  const email = signal("");
  const password = signal("");
  const cloudWebUrl = signal("");
  const supabaseUrl = signal("");
  const anonKey = signal("");
  const seeded = signal(false);

  effect(() => {
    const cfg = getCloudProjectConfig();
    if (!seeded() && (cfg.anonKey.length > 0 || cfg.supabaseUrl.length > 0 || (cfg.cloudWebUrl ?? "").length > 0)) {
      if (cfg.cloudWebUrl) cloudWebUrl.set(cfg.cloudWebUrl);
      supabaseUrl.set(cfg.supabaseUrl);
      anonKey.set(cfg.anonKey);
      seeded.set(true);
    }
  });

  const handleDiscover = async () => {
    const url = cloudWebUrl().trim();
    if (!url || isCloudDiscoverLoading()) return;
    const found = await discoverCloudProject(url);
    if (found) {
      cloudWebUrl.set(found.cloudWebUrl);
      supabaseUrl.set(found.supabaseUrl);
      anonKey.set(found.supabaseAnonKey);
    }
  };

  const submitDaemonCloud = () => {
    if (!email().trim() || password().length < 6 || isCloudAuthLoading()) return;
    void daemonCloudAuth(
      authMode(),
      email(),
      password(),
      supabaseUrl(),
      anonKey(),
      cloudWebUrl(),
    ).then((ok) => {
      if (ok) password.set("");
    });
  };

  return (
    <If when={isCloudPanelOpen()}>
      <View class="w-80 border-l border-border bg-card flex-col">
        <View class="flex-row items-center justify-between border-b border-border px-4 py-3">
          <Text class="text-sm font-semibold text-foreground">{t("cloud.title")}</Text>
          <Button
            label={t("dashboard.close")}
            size="xs"
            variant="ghost"
            onPress={() => setCloudPanelOpen(false)}
          />
        </View>

        <Scroll class="flex-1 p-3.5">
          <View class="flex-col gap-3">
            <If
              when={Boolean(getCloudStatus()?.authenticated)}
              else={
                <View class="flex-col gap-3">
                  <Text class="text-xs text-muted-foreground">{t("cloud.drawer_intro")}</Text>

                  <View class="flex-row items-center gap-1 rounded-(--radius) bg-muted p-1">
                    <View class="flex-1">
                      <Button
                        label={t("cloud.sign_in")}
                        size="xs"
                        variant="ghost"
                        selected={authMode() === "login"}
                        onPress={() => authMode.set("login")}
                      />
                    </View>
                    <View class="flex-1">
                      <Button
                        label={t("cloud.sign_up")}
                        size="xs"
                        variant="ghost"
                        selected={authMode() === "signup"}
                        onPress={() => authMode.set("signup")}
                      />
                    </View>
                  </View>

                  <TextField
                    label={t("cloud.email")}
                    value={email()}
                    onChange={(v) => email.set(v)}
                    placeholder={t("cloud.email_placeholder")}
                    keyboardType="email-address"
                    autoCapitalize="none"
                    autoCorrect={false}
                  />
                  <TextField
                    label={t("cloud.password")}
                    value={password()}
                    onChange={(v) => password.set(v)}
                    onSubmit={submitDaemonCloud}
                    placeholder={t("cloud.password_placeholder")}
                    masked
                    autoCapitalize="none"
                    autoCorrect={false}
                  />

                  {/* Cloud Web URL Auto-Discovery */}
                  <View class="flex-col gap-1.5 pt-2 border-t border-border">
                    <TextField
                      label={t("cloud.cloud_web_url")}
                      value={cloudWebUrl()}
                      onChange={(v) => cloudWebUrl.set(v)}
                      onSubmit={() => void handleDiscover()}
                      placeholder={t("cloud.cloud_web_url_placeholder")}
                      keyboardType="url"
                      autoCapitalize="none"
                      autoCorrect={false}
                    />
                    <Button
                      label={
                        isCloudDiscoverLoading()
                          ? t("cloud.discovering")
                          : t("cloud.discover_button")
                      }
                      size="xs"
                      variant="secondary"
                      disabled={!cloudWebUrl().trim() || isCloudDiscoverLoading()}
                      onPress={() => void handleDiscover()}
                    />
                  </View>

                  <TextField
                    label={t("cloud.supabase_url")}
                    value={supabaseUrl()}
                    onChange={(v) => supabaseUrl.set(v)}
                    placeholder={SUPABASE_URL_PLACEHOLDER}
                    keyboardType="url"
                    autoCapitalize="none"
                    autoCorrect={false}
                  />
                  <TextField
                    label={t("cloud.anon_key")}
                    value={anonKey()}
                    onChange={(v) => anonKey.set(v)}
                    onSubmit={submitDaemonCloud}
                    placeholder={t("cloud.anon_key_optional")}
                    autoCapitalize="none"
                    autoCorrect={false}
                  />

                  <If when={Boolean(getCloudAuthError())}>
                    <View class="rounded-(--radius) border border-status-failed/40 bg-status-failed-soft px-2.5 py-2">
                      <Text class="text-xs text-status-failed">{getCloudAuthError()}</Text>
                    </View>
                  </If>

                  <Button
                    label={
                      isCloudAuthLoading()
                        ? t("cloud.connecting")
                        : authMode() === "signup"
                          ? t("cloud.submit_drawer_signup")
                          : t("cloud.submit_drawer_login")
                    }
                    size="sm"
                    variant="primary"
                    disabled={!email().trim() || password().length < 6 || isCloudAuthLoading()}
                    onPress={submitDaemonCloud}
                  />
                </View>
              }
            >
              <View class="flex-col gap-3">
                <View class="flex-col gap-1.5 rounded-(--radius) border border-border bg-background p-3">
                  <View class="flex-row items-center justify-between gap-2">
                    <Text class="text-xs font-semibold text-foreground line-clamp-1">
                      {getCloudStatus()?.email ?? t("cloud.signed_in")}
                    </Text>
                    <StatusBadge
                      status={getCloudStatus()?.realtime_connected ? "running" : "idle"}
                      label={
                        getCloudStatus()?.realtime_connected
                          ? t("cloud.realtime_live")
                          : t("cloud.polling")
                      }
                    />
                  </View>
                  <Text class="text-xs text-muted-foreground line-clamp-1">
                    {getCloudStatus()?.supabase_url ?? ""}
                  </Text>
                  <If when={Boolean(getCloudStatus()?.cloud_web_url)}>
                    <Text class="text-xs text-muted-foreground line-clamp-1">
                      {getCloudStatus()?.cloud_web_url ?? ""}
                    </Text>
                  </If>
                  <Text class="text-xs text-muted-foreground">
                    {t("cloud.nodes_summary", {
                      count: getCloudStatus()?.cloud_node_count ?? allNodes().length,
                    })}
                  </Text>
                  <If when={Boolean(getCloudStatus()?.last_sync_at)}>
                    <Text class="text-xs text-muted-foreground">
                      {t("cloud.last_sync", {
                        time: formatRelativeTime(getCloudStatus()?.last_sync_at ?? Date.now()),
                      })}
                    </Text>
                  </If>
                  <If when={Boolean(getCloudStatus()?.last_error)}>
                    <Text class="text-xs text-status-failed">
                      {getCloudStatus()?.last_error}
                    </Text>
                  </If>
                </View>

                <If when={isCloudMode()}>
                  <View class="flex-col gap-2 rounded-(--radius) border border-border bg-background p-3">
                    <Text class="text-xs font-semibold text-muted-foreground">
                      {t("cloud.waiting_alerts_heading")}
                    </Text>
                    <Toggle
                      label={t("cloud.browser_alerts_toggle")}
                      checked={isAlertsEnabled()}
                      onChange={(checked) => void setWaitingAlertsEnabled(checked)}
                    />
                    <If when={getNotificationPermission() !== "granted"}>
                      <Button
                        label={t("cloud.enable_browser_alerts")}
                        size="xs"
                        variant="secondary"
                        onPress={() => void requestWaitingAlertsPermission()}
                      />
                    </If>
                  </View>
                </If>

                <View class="flex-row items-center gap-2">
                  <Button
                    label={t("cloud.sync_now")}
                    size="sm"
                    variant="secondary"
                    onPress={() =>
                      void (isCloudMode() ? syncCloudNow() : daemonCloudSync())
                    }
                  />
                  <Button
                    label={t("cloud.sign_out")}
                    size="sm"
                    variant="danger"
                    onPress={() =>
                      void (isCloudMode() ? cloudSignOut() : daemonCloudLogout())
                    }
                  />
                </View>
              </View>
            </If>
          </View>
        </Scroll>
      </View>
    </If>
  );
}

export function Dashboard() {
  const sortedWidgets = () => {
    const b = activeBoard();
    if (!b) return [];
    return [...b.widgets].sort((a, c) => a.sort_order - c.sort_order);
  };

  return (
    <View class="flex-1 bg-background flex-col">
      {/* Top Command Header */}
      <View class="flex-row flex-wrap items-center justify-between gap-3 border-b border-border bg-card px-4 py-2.5">
        <View class="flex-row items-center gap-3">
          <View class="flex-row items-center gap-2">
            <StatusDot status={isConnected() ? "running" : "failed"} size="md" />
            <Text class="text-base font-semibold text-foreground">{t("app.name")}</Text>
          </View>

          <If when={isWebLocalMode()}>
            <View class="rounded-full bg-accent px-2.5 py-0.5">
              <Text class="text-xs font-medium text-accent-foreground">
                {t("dashboard.local_web")}
              </Text>
            </View>
          </If>

          <If when={getNode()}>
            {(n) => (
              <View class="rounded-full bg-muted px-2.5 py-0.5">
                <Text class="text-xs text-muted-foreground">
                  {n().hostname} · {n().os}
                </Text>
              </View>
            )}
          </If>

          <If when={isCloudMode() && Boolean(getCloudStatus()?.email)}>
            <View class="rounded-full bg-muted px-2.5 py-0.5">
              <Text class="text-xs text-muted-foreground">
                {getCloudStatus()?.email} ·{" "}
                {getCloudStatus()?.realtime_connected ? t("dashboard.live") : t("dashboard.cloud")}
              </Text>
            </View>
          </If>

          <If when={waitingTasks().length > 0}>
            <StatusBadge
              status="waiting_input"
              label={t("status.waiting_count", { count: waitingTasks().length })}
            />
          </If>

          <If when={runningTasks().length > 0}>
            <StatusBadge
              status="running"
              label={t("status.running_count", { count: runningTasks().length })}
            />
          </If>

          <If when={failedTasks().length > 0}>
            <StatusBadge
              status="failed"
              label={t("status.failed_count", { count: failedTasks().length })}
            />
          </If>
        </View>

        <View class="flex-row flex-wrap items-center gap-2 min-w-0 max-w-full">
          <If when={allBoards().length > 0}>
            <BoardTabs
              boards={allBoards()}
              activeId={getActiveBoardId()}
              onSelect={selectBoard}
            />
          </If>

          <If when={isDesktop && platform.idiom !== "terminal"}>
            <Button
              label={isHudOpen() ? t("dashboard.hide_hud") : t("dashboard.float_hud")}
              size="sm"
              variant={isHudOpen() ? "primary" : "secondary"}
              onPress={toggleHud}
            />
          </If>

          <Button
            label={t("dashboard.nodes_count", { count: allNodes().length })}
            size="sm"
            variant={isNodesPanelOpen() ? "primary" : "secondary"}
            onPress={() => setNodesPanelOpen(!isNodesPanelOpen())}
          />

          <If when={!isCloudMode()}>
            <Button
              label={t("dashboard.sources")}
              size="sm"
              variant={isSourcesPanelOpen() ? "primary" : "secondary"}
              onPress={() => setSourcesPanelOpen(!isSourcesPanelOpen())}
            />
          </If>

          <Button
            label={
              getCloudStatus()?.realtime_connected
                ? t("dashboard.cloud_live")
                : t("dashboard.cloud")
            }
            size="sm"
            variant={isCloudPanelOpen() ? "primary" : "secondary"}
            onPress={() => setCloudPanelOpen(!isCloudPanelOpen())}
          />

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

          <LinkButton label="GitHub" href="https://github.com/junjiepro/lian" />

          <Button
            label={isCloudMode() ? t("dashboard.sync") : t("dashboard.refresh")}
            size="sm"
            variant="ghost"
            onPress={refreshAllSources}
          />
        </View>
      </View>

      {/* Non-blocking App / Web Update Banner */}
      <UpdateBanner />

      {/* Node Filter Strip (visible when multiple mesh nodes are active) */}
      <If when={allNodes().length > 1}>
        <View class="flex-row items-center gap-1.5 border-b border-border bg-card/60 px-4 py-1.5">
          <Text class="text-xs text-muted-foreground mr-1">
            {t("dashboard.node_filter_label")}
          </Text>
          <Button
            label={t("dashboard.all_nodes")}
            size="xs"
            variant="ghost"
            selected={getActiveNodeFilter() === "all"}
            onPress={() => setActiveNodeFilter("all")}
          />
          <Each of={allNodes()} key={(n) => n.node_id}>
            {(n) => (
              <Button
                label={
                  n().is_local
                    ? t("dashboard.local_node_suffix", { hostname: n().hostname })
                    : n().hostname
                }
                size="xs"
                variant="ghost"
                selected={getActiveNodeFilter() === n().node_id}
                onPress={() => setActiveNodeFilter(n().node_id)}
              />
            )}
          </Each>
        </View>
      </If>

      {/* Action Feedback Banner */}
      <If when={getActionFeedback()}>
        {(fb) => (
          <View
            class={`flex-row items-center justify-between border-b px-4 py-1.5 ${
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

      {/* Offline Banner */}
      <If when={!isConnected()}>
        <View class="flex-row items-center justify-between bg-status-waiting-soft border-b border-status-waiting/35 px-4 py-2">
          <Text class="text-xs text-status-waiting font-medium">
            {getLastError() ??
              (isCloudMode()
                ? t("dashboard.offline_cloud")
                : t("dashboard.offline_local", { host: getDaemonHost() }))}
          </Text>
        </View>
      </If>

      {/* Main Content + Optional Drawers */}
      <View class="flex-1 flex-row">
        <Scroll class="flex-1 p-4">
          <If
            when={activeBoard()}
            else={
              <View class="flex-1 items-center justify-center py-12">
                <Text class="text-sm text-muted-foreground">
                  {isCloudMode()
                    ? t("dashboard.loading_boards_cloud")
                    : t("dashboard.loading_boards_local")}
                </Text>
              </View>
            }
          >
            {(board) => (
              <View class="flex-col gap-4">
                <If when={Boolean(board().description)}>
                  <Text class="text-xs text-muted-foreground">{board().description}</Text>
                </If>

                <View class="flex-col gap-3">
                  <Each of={sortedWidgets()} key={(w) => `${board().id}:${w.id}`}>
                    {(widget) => (
                      <WidgetSection boardId={board().id} widget={widget()} />
                    )}
                  </Each>
                </View>
              </View>
            )}
          </If>
        </Scroll>

        <TaskInspector />
        <If when={!isCloudMode()}>
          <SourcesDrawer />
        </If>
        <NodesDrawer />
        <CloudDrawer />
      </View>
    </View>
  );
}
