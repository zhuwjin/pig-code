import {
  Canvas,
  Clipboard,
  Notifications,
  Path2D,
  Text,
  UrlScheme,
  View,
  cleanup,
  effect,
  lifecycle,
  network,
  safeArea,
  signal,
  token,
  untracked,
} from "nsh";
import {
  Button,
  Checkbox,
  DatePicker,
  Dialog,
  DiffView,
  Editor,
  Input,
  NavPage,
  NavStack,
  Progress,
  Radio,
  RadioGroup,
  Select,
  Slider,
  Tab,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  Tabs,
  TextView,
  TimeField,
  Toggle,
  Tree,
  createNavStack,
} from "nsh/base";
import { Arc, Area, Bar, Dot, Grid, Line, Pie, Plot, PlotAxis } from "nsh/base/plot";
import {
  Controller as NshFlowController,
  NshFlowBackground,
  NshFlowControls,
  NshFlowHandle,
  NshFlowMiniMap,
  NshFlowView,
} from "nsh-flow";
import { Application } from "nsh/desktop";
import { BackHandler, Icon as MobileTabIcon, TabBar, isAvailable as hasMobileTabBar } from "nsh/mobile";
import { sessionWorkspacePath, t, workspaceName } from "../../../packages/client-core";
import { Icon, iconSvgMarkup, type IconName } from "./components/icon";
import { ToastBanner, connectionStatusColor } from "./components/ui";
import { MobileAppController } from "./connection";
import { BotsScreen } from "./screens/bots";
import { ChannelChatScreen } from "./screens/channel-chat";
import { ChatDetailScreen } from "./screens/chat-detail";
import { ChatsScreen } from "./screens/chats";
import { InboxScreen } from "./screens/inbox";
import { OnboardingScreen } from "./screens/onboarding";
import { SettingsScreen } from "./screens/settings";

type RootRoute =
  | { kind: "tabs" }
  | { kind: "chat"; sessionId: string }
  | { kind: "channel"; channelId: string };

// Retain `nsh/base` and `nsh/base/plot` components in packaged mobile builds so
// signed UI extensions (such as `com.pigcode.ext.a2ui`) can import them at runtime.
export const RETAINED_EXTENSION_RUNTIME_PARTS = {
  Canvas,
  Clipboard,
  Path2D,
  Plot,
  PlotAxis,
  Arc,
  Area,
  Bar,
  Dot,
  Grid,
  Line,
  Pie,
  Button,
  Checkbox,
  DatePicker,
  Dialog,
  DiffView,
  Editor,
  Input,
  Progress,
  Radio,
  RadioGroup,
  Select,
  Slider,
  Tab,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
  Tabs,
  TextView,
  TimeField,
  Toggle,
  Tree,
  NshFlowController,
  NshFlowBackground,
  NshFlowControls,
  NshFlowHandle,
  NshFlowMiniMap,
  NshFlowView,
};

export function MobileApp(props: { controller?: MobileAppController }) {
  (globalThis as Record<string, unknown>).__pigUiRuntimeParts = RETAINED_EXTENSION_RUNTIME_PARTS;
  const controller = props.controller ?? new MobileAppController();
  const activeTab = signal(0);
  const showAddConnection = signal(false);
  const rootNav = createNavStack<RootRoute>([{ kind: "tabs" }]);

  void controller.hydrate();
  void controller.activateUiExtensions();

  // Deep-link pairing: `pigcode://connect?...` always opens an explicit confirmation dialog.
  const initialUrl = UrlScheme.url();
  if (initialUrl) controller.handleIncomingUrl(initialUrl);
  const stopUrlListener = UrlScheme.on("open", ({ url }) => {
    controller.handleIncomingUrl(url);
  });

  // Incoming shared text from Android's share sheet (`text/plain`).
  let stopOpenTextListener: (() => void) | null = null;
  try {
    stopOpenTextListener = Application.on("openText", ({ text, subject }) => {
      controller.queueSharedText(text, subject);
      const top = rootNav.routes()[rootNav.routes().length - 1];
      if (top?.kind === "chat") return;
      const targetSession =
        controller.store.current()
        ?? controller.store.sessions().find((s) => !s.archived && !s.bot_id)?.id
        ?? null;
      if (targetSession && controller.activeTarget()) {
        controller.store.openSession(targetSession);
        rootNav.push({ kind: "chat", sessionId: targetSession });
      }
    });
  } catch {
    // Platform or capability without openText listener.
  }

  // Foreground resume & network recovery automatically reconnect on edge transitions only.
  let wasBackground = false;
  let wasOffline = false;
  effect(() => {
    const state = lifecycle();
    const online = network().online;
    const resumedFromBackground = wasBackground && state === "active";
    const regainedNetwork = wasOffline && online;
    wasBackground = state !== "active";
    wasOffline = !online;
    if (resumedFromBackground || regainedNetwork) {
      const target = untracked(() => controller.activeTarget());
      const conn = untracked(() => controller.store.connectionState());
      if (target && conn === "disconnected") {
        void controller.store.reconnectNow().catch(() => {});
      }
    }
  });

  // Keep OS app icon badge synced with Inbox count.
  effect(() => {
    const count = controller.inboxCount();
    void Notifications.setBadge(count).catch(() => {});
  });

  // Android back button coordination: close add-connection modal, else pop pushed chat/channel, else return to Chats tab.
  const stopBackListener = BackHandler.on("press", () => {
    if (showAddConnection()) {
      showAddConnection.set(false);
      return true;
    }
    if (rootNav.routes().length > 1) {
      rootNav.pop();
      return true;
    }
    if (activeTab() !== 0) {
      activeTab.set(0);
      return true;
    }
    return false;
  });

  cleanup(() => {
    stopUrlListener();
    stopOpenTextListener?.();
    stopBackListener();
  });

  const openSession = (sessionId: string) => {
    controller.store.openSession(sessionId);
    rootNav.push({ kind: "chat", sessionId });
  };

  const openChannel = (channelId: string) => {
    rootNav.push({ kind: "channel", channelId });
  };

  const sessionMeta = (sessionId: string) =>
    controller.store.sessions().find((s) => s.id === sessionId);

  const sessionTitle = (sessionId: string): string =>
    sessionMeta(sessionId)?.title || t("store.new_task");

  const sessionSubtitle = (sessionId: string): string => {
    const meta = sessionMeta(sessionId);
    if (!meta) return "";
    const path = sessionWorkspacePath(meta);
    return meta.global || !path ? t("mobile.chats.global_sessions") : workspaceName(path);
  };

  const channelTitle = (channelId: string): string => {
    const ch = controller.store.teamChannels().find((c) => c.channel_id === channelId);
    return ch ? `#${ch.name}` : `#${channelId}`;
  };

  const tabMeta: { title: () => string; icon: Exclude<IconName, "pig">; badge?: () => string | null }[] = [
    { title: () => t("mobile.tabs.chats"), icon: "message-square" },
    {
      title: () => t("mobile.tabs.inbox"),
      icon: "inbox",
      badge: () => {
        const count = controller.inboxCount();
        return count > 0 ? String(count) : null;
      },
    },
    { title: () => t("mobile.tabs.bots"), icon: "bot" },
    { title: () => t("mobile.tabs.settings"), icon: "settings" },
  ];

  const tabItems = () =>
    tabMeta.map((item) => ({
      title: item.title(),
      icon: MobileTabIcon({ svg: iconSvgMarkup(item.icon) }),
      ...(item.badge ? { badge: item.badge() } : {}),
    }));

  const renderHostStatusPill = (testID?: string) => (
    <If when={Boolean(controller.activeDeviceLabel())}>
      <Button
        testID={testID}
        class="min-w-0 shrink flex-row items-center gap-1.5 rounded-full border border-border/60 bg-muted/70 px-2 py-0.5"
        onPress={() => {
          if (controller.store.connectionState() === "disconnected") {
            controller.hapticSelect();
            void controller.store.reconnectNow();
          }
        }}
      >
        <View
          class="h-1.5 w-1.5 shrink-0 rounded-full"
          style={{ backgroundColor: connectionStatusColor(controller.store.connectionState()) }}
        />
        <Text style={{ numberOfLines: 1 }} class="min-w-0 shrink text-[10px] font-medium leading-3 text-foreground/85">
          {controller.activeDeviceLabel()}
        </Text>
      </Button>
    </If>
  );

  const renderTabTopBar = (title: string) => (
    <View
      class="flex-row items-center justify-between gap-3 border-b border-border/60 bg-background px-4 pb-2.5"
      style={{ paddingTop: Math.max(12, safeArea().top + 8) }}
    >
      <Text class="text-lg font-semibold tracking-tight text-foreground">{title}</Text>
      {renderHostStatusPill()}
    </View>
  );

  const renderCompactHeaderTitle = (title: () => string, subtitle?: () => string) => (
    <View class="min-w-0 flex-1 justify-center gap-0.5">
      <Text style={{ numberOfLines: 1 }} class="text-[15px] font-semibold leading-5 text-foreground">
        {title()}
      </Text>
      <If when={Boolean(subtitle?.()) || Boolean(controller.activeDeviceLabel())}>
        <View class="min-w-0 flex-row items-center gap-1.5">
          <If when={Boolean(subtitle?.())}>
            <Text style={{ numberOfLines: 1 }} class="min-w-0 shrink text-[11px] leading-4 text-muted-foreground">
              {subtitle?.() ?? ""}
            </Text>
          </If>
          {renderHostStatusPill("mobile-header-host-status")}
        </View>
      </If>
    </View>
  );

  const renderFallbackHeader = (
    title: () => string,
    subtitle?: () => string,
    onBack?: () => void,
    right?: ReturnType<typeof renderControlsButton>,
  ) => (
    <View class="flex-row items-center gap-2 border-b border-border/60 bg-background px-3 py-2.5">
      <If when={Boolean(onBack)}>
        <Button
          accessibilityLabel={t("mobile.chat.close")}
          class="h-8 w-8 items-center justify-center rounded-full"
          onPress={() => onBack?.()}
        >
          <Icon name="chevron-left" size={20} color={token("foreground")} />
        </Button>
      </If>
      {renderCompactHeaderTitle(title, subtitle)}
      <If when={Boolean(right)}>{right}</If>
    </View>
  );

  const renderControlsButton = (controlsOpen: ReturnType<typeof signal<boolean>>) => (
    <Button
      testID="mobile-header-controls"
      accessibilityLabel={t("mobile.chat.controls")}
      class="h-8 w-8 items-center justify-center rounded-full"
      onPress={() => {
        controller.hapticSelect();
        controlsOpen.set(true);
      }}
    >
      <Icon name="sliders-horizontal" size={17} color={token("foreground")} />
    </Button>
  );

  const needsOnboarding = () =>
    controller.hydrated() && !controller.activeTarget() && !showAddConnection();

  return (
    <View testID="pig-mobile-root" class="flex-1 bg-background">
      <If when={needsOnboarding() || showAddConnection()}>
        <OnboardingScreen
          controller={controller}
          onConnected={() => showAddConnection.set(false)}
          onClose={showAddConnection() ? () => showAddConnection.set(false) : undefined}
        />
      </If>

      <If when={!needsOnboarding() && !showAddConnection()}>
        <NavStack state={rootNav} class="flex-1">
          {(route) => {
            if (route.kind === "tabs") {
              return (
                <NavPage headerVisible={false} class="flex-1 bg-background">
                  <View class="flex-1 bg-background">
                    <View class="flex-1">
                      <If when={activeTab() === 0}>
                        <View class="flex-1 bg-background">
                          <ChatsScreen
                            controller={controller}
                            onOpenSession={openSession}
                            onAddConnection={() => showAddConnection.set(true)}
                          />
                        </View>
                      </If>

                      <If when={activeTab() === 1}>
                        <View class="flex-1 bg-background">
                          {renderTabTopBar(t("mobile.inbox.title"))}
                          <InboxScreen
                            controller={controller}
                            onOpenSession={openSession}
                          />
                        </View>
                      </If>

                      <If when={activeTab() === 2}>
                        <View class="flex-1 bg-background">
                          {renderTabTopBar(t("mobile.bots.title"))}
                          <BotsScreen
                            controller={controller}
                            onOpenSession={openSession}
                            onOpenChannel={openChannel}
                          />
                        </View>
                      </If>

                      <If when={activeTab() === 3}>
                        <View class="flex-1 bg-background">
                          {renderTabTopBar(t("mobile.settings.title"))}
                          <SettingsScreen
                            controller={controller}
                            onAddConnection={() => showAddConnection.set(true)}
                          />
                        </View>
                      </If>
                    </View>

                    {/* Native System TabBar on iOS / Android, clean fallback bar on desktop preview/tests */}
                    <If when={hasMobileTabBar}>
                      <TabBar
                        testID="mobile-tab-bar"
                        items={tabItems()}
                        selectedIndex={activeTab()}
                        onChange={({ index }) => {
                          controller.hapticSelect();
                          activeTab.set(index);
                        }}
                        class="bg-background"
                      />
                    </If>
                    <If when={!hasMobileTabBar}>
                      <View
                        testID="mobile-tab-bar-fallback"
                        class="flex-row border-t border-border/70 bg-background px-2 pt-2"
                        style={{ paddingBottom: Math.max(8, safeArea().bottom) }}
                      >
                        <Each of={tabMeta} key={(item) => item.icon}>
                          {(item, index) => {
                            const selected = () => activeTab() === index();
                            const badge = () => item().badge?.() ?? null;
                            return (
                              <Button
                                testID={`mobile-tab-${index()}`}
                                class="flex-1 items-center gap-0.5 py-1"
                                onPress={() => activeTab.set(index())}
                              >
                                <View class="relative items-center justify-center">
                                  <Icon
                                    name={item().icon}
                                    size={18}
                                    color={selected() ? token("primary") : token("muted-foreground")}
                                  />
                                  <If when={Boolean(badge())}>
                                    <View class="absolute -right-2.5 -top-1 min-w-4 items-center justify-center rounded-full bg-destructive px-1">
                                      <Text class="text-[9px] font-semibold text-primary-foreground">
                                        {badge() ?? ""}
                                      </Text>
                                    </View>
                                  </If>
                                </View>
                                <Text class={selected() ? "text-[11px] font-semibold text-primary" : "text-[11px] text-muted-foreground"}>
                                  {item().title()}
                                </Text>
                              </Button>
                            );
                          }}
                        </Each>
                      </View>
                    </If>
                  </View>
                </NavPage>
              );
            }

            if (route.kind === "chat") {
              const chatRoute = route;
              const controlsOpen = signal(false);
              return (
                <NavPage
                  title={sessionTitle(chatRoute.sessionId)}
                  headerTitle={renderCompactHeaderTitle(
                    () => sessionTitle(chatRoute.sessionId),
                    () => sessionSubtitle(chatRoute.sessionId),
                  )}
                  headerRight={renderControlsButton(controlsOpen)}
                  headerClass="bg-background text-foreground"
                  headerShadowVisible={false}
                  hidesBottomBarWhenPushed
                  header={renderFallbackHeader(
                    () => sessionTitle(chatRoute.sessionId),
                    () => sessionSubtitle(chatRoute.sessionId),
                    () => rootNav.pop(),
                    renderControlsButton(controlsOpen),
                  )}
                  class="flex-1 bg-background"
                >
                  <ChatDetailScreen
                    controller={controller}
                    sessionId={chatRoute.sessionId}
                    controlsOpen={controlsOpen}
                    onOpenSession={openSession}
                    onBack={() => rootNav.pop()}
                  />
                </NavPage>
              );
            }

            const channelRoute = route;
            return (
              <NavPage
                title={channelTitle(channelRoute.channelId)}
                headerTitle={renderCompactHeaderTitle(() => channelTitle(channelRoute.channelId))}
                headerClass="bg-background text-foreground"
                headerShadowVisible={false}
                hidesBottomBarWhenPushed
                header={renderFallbackHeader(
                  () => channelTitle(channelRoute.channelId),
                  undefined,
                  () => rootNav.pop(),
                )}
                class="flex-1 bg-background"
              >
                <ChannelChatScreen
                  controller={controller}
                  channelId={channelRoute.channelId}
                />
              </NavPage>
            );
          }}
        </NavStack>
      </If>

      {/* Floating Auto-Dismiss Toast Notifications */}
      <ToastBanner
        toast={() => controller.toast()}
        topOffset={Math.max(12, safeArea().top + 8)}
        onDismiss={() => controller.dismissToast()}
      />

      {/* Untrusted pigcode:// Deep-Link Confirmation Dialog */}
      <If when={controller.pendingPairing() !== null}>
        <Dialog
          open
          animation="fade"
          onOpenChange={({ open }) => {
            if (!open) controller.pendingPairing.set(null);
          }}
          backdropClass="bg-black/55"
          class="m-auto w-[332px] max-w-[88%] rounded-2xl border border-border bg-popover p-5 shadow-xl"
          accessibilityLabel={t("mobile.connect.confirm_title")}
        >
          {() => {
            const pending = controller.pendingPairing()!;
            const body = pending.mode === "lan"
              ? t("mobile.connect.confirm_lan_body", { name: pending.name, url: pending.url })
              : t("mobile.connect.confirm_relay_body", { url: pending.relayUrl });
            return (
              <View class="gap-4">
                <Text class="text-base font-semibold text-foreground">{t("mobile.connect.confirm_title")}</Text>
                <Text class="text-sm leading-5 text-muted-foreground">{body}</Text>
                <View class="flex-row justify-end gap-2 pt-1">
                  <Button
                    testID="mobile-pair-cancel"
                    class="rounded-xl border border-border px-4 py-2"
                    onPress={() => controller.pendingPairing.set(null)}
                  >
                    <Text class="text-sm text-foreground">{t("mobile.connect.cancel")}</Text>
                  </Button>
                  <Button
                    testID="mobile-pair-confirm"
                    class="rounded-xl bg-primary px-4 py-2"
                    onPress={() => {
                      controller.dismissToast();
                      void controller.confirmPendingPairing().then(() => {
                        if (controller.activeTarget()) showAddConnection.set(false);
                      });
                    }}
                  >
                    <Text class="text-sm font-medium text-primary-foreground">
                      {t("mobile.connect.confirm_connect")}
                    </Text>
                  </Button>
                </View>
              </View>
            );
          }}
        </Dialog>
      </If>
    </View>
  );
}
