import { List, Scroll, Text, View, safeArea, signal, token } from "nsh";
import { Button, Input, Sheet } from "nsh/base";
import {
  formatCompactDuration,
  sessionWorkspacePath,
  t,
  workspaceName,
  type SessionMeta,
} from "../../../../packages/client-core";
import { Icon } from "../components/icon";
import type { MobileAppController } from "../connection";

function formatSessionAge(updatedAtSec: number): string {
  const diffMs = Math.max(0, Date.now() - updatedAtSec * 1000);
  if (diffMs < 60_000) return formatCompactDuration(diffMs);
  const mins = Math.floor(diffMs / 60_000);
  if (mins < 60) return `${mins}m`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours}h`;
  return `${Math.floor(hours / 24)}d`;
}

function connectionBadge(state: string): { label: string; color: string } {
  switch (state) {
    case "connected":
      return { label: t("mobile.status.connected"), color: token("success") };
    case "connecting":
      return { label: t("mobile.status.connecting"), color: token("warning") };
    case "reconnecting":
      return { label: t("mobile.status.reconnecting"), color: token("warning") };
    case "disconnected":
      return { label: t("mobile.status.disconnected"), color: token("destructive") };
    default:
      return { label: t("mobile.status.idle"), color: token("muted-foreground") };
  }
}

export function ChatsScreen(props: {
  controller: MobileAppController;
  onOpenSession: (sessionId: string) => void;
  onAddConnection: () => void;
}) {
  const { controller } = props;
  const { store } = controller;
  const query = signal("");
  const newSheetOpen = signal(false);
  const deviceSheetOpen = signal(false);
  const selectedWorkspace = signal("");
  const refreshing = signal(false);

  const filteredSessions = () => {
    const q = query().trim().toLowerCase();
    return store.sessions().filter((s) => {
      if (s.archived) return false;
      if (!q) return true;
      const title = (s.title || "").toLowerCase();
      const ws = workspaceName(sessionWorkspacePath(s)).toLowerCase();
      return title.includes(q) || ws.includes(q);
    });
  };

  const statusInfo = () => connectionBadge(store.connectionState());

  const handleRefresh = async () => {
    refreshing.set(true);
    try {
      if (store.connectionState() !== "connected") {
        await controller.store.reconnectNow();
      }
      store.refreshSessions();
      await controller.refreshRelayDevices();
    } finally {
      refreshing.set(false);
    }
  };

  const startNewChat = () => {
    const ws = selectedWorkspace() || store.workspaces().find((w) => !w.hidden)?.path || store.cwd();
    controller.hapticImpact("light");
    newSheetOpen.set(false);
    store.createSession(ws && ws !== "." ? ws : undefined);
  };

  return (
    <View testID="mobile-chats-screen" class="flex-1 bg-background">
      {/* Compact Brand + Device Switcher Header */}
      <View
        class="flex-row items-center justify-between gap-2.5 border-b border-border/60 bg-background px-4 pb-2.5"
        style={{ paddingTop: Math.max(12, safeArea().top + 8) }}
      >
        <View class="min-w-0 flex-1 flex-row items-center gap-2.5">
          <Icon name="pig" size={22} />
          <Button
            testID="mobile-device-switcher"
            class="min-w-0 shrink flex-row items-center gap-1.5 rounded-full bg-muted/60 px-2.5 py-1.5"
            onPress={() => {
              controller.hapticSelect();
              deviceSheetOpen.set(true);
            }}
          >
            <View
              class="h-2 w-2 shrink-0 rounded-full"
              style={{ backgroundColor: statusInfo().color }}
            />
            <Text style={{ numberOfLines: 1 }} class="min-w-0 shrink text-xs font-medium text-foreground">
              {controller.activeDeviceLabel() || t("mobile.status.idle")}
            </Text>
            <Text class="shrink-0 text-[11px] text-muted-foreground">{statusInfo().label}</Text>
            <Icon name="chevron-down" size={13} color={token("muted-foreground")} />
          </Button>
        </View>

        <View class="shrink-0 flex-row items-center gap-2">
          <If when={store.connectionState() === "disconnected"}>
            <Button
              testID="mobile-reconnect-btn"
              class="rounded-full border border-border px-2.5 py-1"
              onPress={() => void store.reconnectNow()}
            >
              <Text class="text-xs font-medium text-foreground">{t("mobile.status.reconnect")}</Text>
            </Button>
          </If>

          <Button
            testID="mobile-new-chat-btn"
            accessibilityLabel={t("mobile.chats.new_session")}
            class="h-8 w-8 shrink-0 items-center justify-center rounded-full bg-primary"
            onPress={() => {
              controller.hapticSelect();
              newSheetOpen.set(true);
            }}
          >
            <Icon name="plus" size={17} color={token("primary-foreground")} />
          </Button>
        </View>
      </View>

      {/* Subtle Search Bar */}
      <View class="px-4 pb-2 pt-2.5">
        <Input
          testID="mobile-chats-search"
          value={query()}
          placeholder={t("mobile.chats.search_placeholder")}
          onChange={({ value }) => query.set(value)}
          class="rounded-full border border-border/70 bg-muted/40 px-3.5 py-2 text-sm text-foreground"
        />
      </View>

      {/* Clean Minimal Session List */}
      <List<SessionMeta>
        testID="mobile-session-list"
        class="flex-1"
        each={filteredSessions()}
        keyExtractor={(s) => s.id}
        refreshing={refreshing()}
        onRefresh={() => void handleRefresh()}
        empty={
          <View class="items-center justify-center gap-2 px-8 py-16">
            <Icon name="message-square" size={32} color={token("muted-foreground")} />
            <Text class="text-base font-medium text-foreground">{t("mobile.chats.empty_title")}</Text>
            <Text class="text-center text-xs text-muted-foreground">{t("mobile.chats.empty_subtitle")}</Text>
            <Button
              testID="mobile-empty-new-chat"
              class="mt-3 rounded-full bg-primary px-4 py-2.5"
              onPress={() => newSheetOpen.set(true)}
            >
              <Text class="text-sm font-medium text-primary-foreground">{t("mobile.chats.new_session")}</Text>
            </Button>
          </View>
        }
      >
        {(session) => {
          const isRunning = () => Boolean(store.running()[session().id]);
          const hasApproval = () => (store.approvals()[session().id]?.length ?? 0) > 0;
          const hasQuestion = () => Boolean(store.questions()[session().id]);
          const wsLabel = () => {
            const path = sessionWorkspacePath(session());
            return session().global || !path ? t("mobile.chats.global_sessions") : workspaceName(path);
          };
          return (
            <Button
              testID={`mobile-session-row-${session().id}`}
              class="mx-3 flex-row items-center gap-3 border-b border-border/50 px-2 py-3.5"
              onPress={() => {
                controller.hapticSelect();
                props.onOpenSession(session().id);
              }}
            >
              <View class="min-w-0 flex-1 gap-1">
                <View class="flex-row items-center gap-2">
                  <If when={hasApproval()}>
                    <View class="h-2 w-2 shrink-0 rounded-full bg-warning" />
                  </If>
                  <If when={!hasApproval() && hasQuestion()}>
                    <View class="h-2 w-2 shrink-0 rounded-full bg-info" />
                  </If>
                  <If when={!hasApproval() && !hasQuestion() && isRunning()}>
                    <Icon name="loader-circle" size={13} class="shrink-0 animate-spin" color={token("muted-foreground")} />
                  </If>
                  <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-[14px] font-medium leading-5 text-foreground">
                    {session().title || t("store.new_task")}
                  </Text>
                  <Text class="shrink-0 text-[11px] text-muted-foreground">
                    {formatSessionAge(session().updated_at)}
                  </Text>
                </View>
                <View class="flex-row items-center gap-2">
                  <Text style={{ numberOfLines: 1 }} class="min-w-0 shrink text-xs text-muted-foreground">
                    {wsLabel()}
                  </Text>
                  <If when={hasApproval()}>
                    <Text class="text-[11px] font-medium text-warning">
                      {`· ${t("mobile.chats.approval_badge")}`}
                    </Text>
                  </If>
                  <If when={!hasApproval() && hasQuestion()}>
                    <Text class="text-[11px] font-medium text-info">
                      {`· ${t("mobile.chats.question_badge")}`}
                    </Text>
                  </If>
                  <If when={!hasApproval() && !hasQuestion() && isRunning()}>
                    <Text class="text-[11px] text-muted-foreground">
                      {`· ${t("mobile.chats.running_badge")}`}
                    </Text>
                  </If>
                </View>
              </View>
              <Icon name="chevron-right" size={15} color={token("muted-foreground")} />
            </Button>
          );
        }}
      </List>

      {/* New Chat Sheet */}
      <Sheet
        open={newSheetOpen()}
        onOpenChange={({ open }) => newSheetOpen.set(open)}
        side="bottom"
        closeOnSwipe
        grabber
        grabberClass="mx-auto my-2 h-1 w-10 rounded-full bg-border"
        backdropClass="bg-black/50"
        popupClass="rounded-t-2xl border-t border-border bg-popover px-5 pb-6 pt-2"
        accessibilityLabel={t("mobile.chats.new_session")}
      >
        <View class="gap-4">
          <Text class="text-base font-semibold text-foreground">{t("mobile.chats.new_session")}</Text>
          <View class="gap-2">
            <Text class="text-xs font-medium text-muted-foreground">{t("mobile.chats.workspace_label")}</Text>
            <Scroll class="max-h-56">
              <View class="gap-1.5">
                <Each of={store.workspaces().filter((w) => !w.hidden)} key={(w) => w.path}>
                  {(ws) => {
                    const active = () => (selectedWorkspace() || store.cwd()) === ws().path;
                    return (
                      <Button
                        class={active()
                          ? "flex-row items-center justify-between rounded-xl border border-primary bg-primary/10 px-3.5 py-2.5"
                          : "flex-row items-center justify-between rounded-xl border border-border bg-background px-3.5 py-2.5"}
                        onPress={() => {
                          controller.hapticSelect();
                          selectedWorkspace.set(ws().path);
                        }}
                      >
                        <View class="min-w-0 flex-1">
                          <Text class="truncate text-sm font-medium text-foreground">
                            {workspaceName(ws().path)}
                          </Text>
                          <Text class="truncate font-mono text-[11px] text-muted-foreground">{ws().path}</Text>
                        </View>
                        <If when={active()}>
                          <Icon name="check" size={16} color={token("primary")} />
                        </If>
                      </Button>
                    );
                  }}
                </Each>
              </View>
            </Scroll>
          </View>
          <Button
            testID="mobile-confirm-new-chat"
            class="items-center rounded-xl bg-primary py-3"
            onPress={startNewChat}
          >
            <Text class="text-sm font-medium text-primary-foreground">{t("mobile.chats.create_button")}</Text>
          </Button>
        </View>
      </Sheet>

      {/* Device / Host Switcher Sheet */}
      <Sheet
        open={deviceSheetOpen()}
        onOpenChange={({ open }) => deviceSheetOpen.set(open)}
        side="bottom"
        closeOnSwipe
        grabber
        grabberClass="mx-auto my-2 h-1 w-10 rounded-full bg-border"
        backdropClass="bg-black/50"
        popupClass="rounded-t-2xl border-t border-border bg-popover px-5 pb-6 pt-2"
        accessibilityLabel={t("mobile.chats.select_device")}
      >
        <View class="gap-4">
          <View class="flex-row items-center justify-between">
            <Text class="text-base font-semibold text-foreground">{t("mobile.chats.select_device")}</Text>
            <Button
              testID="mobile-sheet-add-connection"
              class="rounded-lg bg-primary px-3 py-1.5"
              onPress={() => {
                deviceSheetOpen.set(false);
                props.onAddConnection();
              }}
            >
              <Text class="text-xs font-medium text-primary-foreground">{t("mobile.connect.add_connection")}</Text>
            </Button>
          </View>

          <If when={controller.relayDevices().length > 0}>
            <View class="gap-2">
              <Text class="text-xs font-medium text-muted-foreground">{t("mobile.settings.relay_devices")}</Text>
              <Each of={controller.relayDevices()} key={(d) => d.device_id}>
                {(device) => (
                  <Button
                    disabled={!device().online}
                    class="flex-row items-center justify-between rounded-xl border border-border bg-background px-3.5 py-2.5 disabled:opacity-40"
                    onPress={() => {
                      deviceSheetOpen.set(false);
                      void controller.connectRelayDevice(device());
                    }}
                  >
                    <View class="flex-row items-center gap-2.5">
                      <Icon name={device().online ? "wifi" : "wifi-off"} size={15} color={device().online ? token("success") : token("muted-foreground")} />
                      <View>
                        <Text class="text-sm font-medium text-foreground">{device().name}</Text>
                        <Text class="text-[11px] text-muted-foreground">{device().os}</Text>
                      </View>
                    </View>
                    <Icon name="chevron-right" size={15} color={token("muted-foreground")} />
                  </Button>
                )}
              </Each>
            </View>
          </If>

          <If when={controller.lanHosts().length > 0}>
            <View class="gap-2">
              <Text class="text-xs font-medium text-muted-foreground">{t("mobile.settings.lan_hosts")}</Text>
              <Each of={controller.lanHosts()} key={(h) => h.id}>
                {(host) => (
                  <Button
                    class="flex-row items-center justify-between rounded-xl border border-border bg-background px-3.5 py-2.5"
                    onPress={() => {
                      deviceSheetOpen.set(false);
                      void controller.connectLanHost({ url: host().url, token: host().token, name: host().name });
                    }}
                  >
                    <View class="min-w-0 flex-1 flex-row items-center gap-2.5">
                      <Icon name="monitor" size={15} color={token("muted-foreground")} />
                      <View class="min-w-0 flex-1">
                        <Text class="truncate text-sm font-medium text-foreground">{host().name}</Text>
                        <Text class="truncate font-mono text-[11px] text-muted-foreground">{host().url}</Text>
                      </View>
                    </View>
                    <Icon name="chevron-right" size={15} color={token("muted-foreground")} />
                  </Button>
                )}
              </Each>
            </View>
          </If>
        </View>
      </Sheet>
    </View>
  );
}
