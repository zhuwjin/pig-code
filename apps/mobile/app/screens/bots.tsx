import { Scroll, Text, View, effect, signal, token } from "nsh";
import { Button } from "nsh/base";
import { t, type BotProfile, type TeamChannel } from "../../../../packages/client-core";
import { Icon } from "../components/icon";
import { EmptyState, SegmentedControl } from "../components/ui";
import type { MobileAppController } from "../connection";

export function BotsScreen(props: {
  controller: MobileAppController;
  onOpenSession: (sessionId: string) => void;
  onOpenChannel: (channelId: string) => void;
}) {
  const { controller } = props;
  const { store } = controller;
  const segment = signal<"bots" | "channels">("bots");
  const awaitingNewBotSession = signal<string | null>(null);

  effect(() => {
    const waitingPrev = awaitingNewBotSession();
    const cur = store.current();
    if (waitingPrev !== null && cur && cur !== waitingPrev) {
      queueMicrotask(() => {
        if (awaitingNewBotSession() !== waitingPrev) return;
        awaitingNewBotSession.set(null);
        props.onOpenSession(cur);
      });
    }
  });

  const startBotChat = (bot: BotProfile) => {
    controller.hapticSelect();
    // Reuse latest existing direct session for this bot if available, else create one.
    const existing = store.sessions().find((s) => s.bot_id === bot.bot_id && !s.channel_id && !s.archived);
    if (existing) {
      store.openSession(existing.id);
      props.onOpenSession(existing.id);
      return;
    }
    awaitingNewBotSession.set(store.current() ?? "");
    store.createSession("", bot.bot_id);
  };

  const openChannel = (channel: TeamChannel) => {
    controller.hapticSelect();
    void store.openTeamChannel(channel.channel_id);
    props.onOpenChannel(channel.channel_id);
  };

  return (
    <View testID="mobile-bots-screen" class="flex-1 bg-background">
      {/* Segmented switcher */}
      <View class="border-b border-border/60 px-4 py-2.5">
        <SegmentedControl<"bots" | "channels">
          options={[
            { id: "bots", label: t("mobile.bots.tab_bots"), icon: "bot", testID: "mobile-bots-tab-bots" },
            { id: "channels", label: t("mobile.bots.tab_channels"), icon: "users", testID: "mobile-bots-tab-channels" },
          ]}
          value={segment}
          onChange={(next) => {
            controller.hapticSelect();
            segment.set(next);
            if (next === "channels") void store.loadTeamChannels();
          }}
        />
      </View>

      <Scroll class="flex-1">
        <View class="gap-2.5 px-4 py-4">
          <If when={segment() === "bots"}>
            <View class="gap-2.5">
              <If when={store.bots().length === 0}>
                <EmptyState icon="bot" title={t("mobile.bots.empty_bots")} />
              </If>
              <Each of={store.bots()} key={(b) => b.bot_id}>
                {(bot) => (
                  <Button
                    testID={`mobile-bot-row-${bot().bot_id}`}
                    class="flex-row items-center gap-3 rounded-2xl border border-border/80 bg-card px-4 py-3.5"
                    onPress={() => startBotChat(bot())}
                  >
                    <View class="h-10 w-10 shrink-0 items-center justify-center rounded-full border border-primary/20 bg-primary/10">
                      <Icon name="bot" size={19} color={token("primary")} />
                    </View>
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text style={{ numberOfLines: 1 }} class="text-sm font-semibold text-foreground">
                        {bot().name}
                      </Text>
                      <If when={(bot().description || "").length > 0}>
                        <Text class="line-clamp-2 text-xs leading-4 text-muted-foreground">
                          {bot().description}
                        </Text>
                      </If>
                    </View>
                    <View class="rounded-full bg-muted px-3 py-1">
                      <Text class="text-xs font-medium text-foreground">{t("mobile.bots.start_chat")}</Text>
                    </View>
                  </Button>
                )}
              </Each>
            </View>
          </If>

          <If when={segment() === "channels"}>
            <View class="gap-2.5">
              <If when={store.teamChannels().length === 0}>
                <EmptyState icon="users" title={t("mobile.bots.empty_channels")} />
              </If>
              <Each of={store.teamChannels()} key={(c) => c.channel_id}>
                {(channel) => {
                  const unread = () => store.teamUnread()[channel().channel_id] ?? 0;
                  return (
                    <Button
                      testID={`mobile-channel-row-${channel().channel_id}`}
                      class="flex-row items-center gap-3 rounded-2xl border border-border/80 bg-card px-4 py-3.5"
                      onPress={() => openChannel(channel())}
                    >
                      <View class="h-10 w-10 shrink-0 items-center justify-center rounded-full border border-border/60 bg-muted/70">
                        <Icon name="hash" size={17} color={token("foreground")} />
                      </View>
                      <View class="min-w-0 flex-1 gap-0.5">
                        <Text style={{ numberOfLines: 1 }} class="text-sm font-semibold text-foreground">
                          {channel().name}
                        </Text>
                        <Text style={{ numberOfLines: 1 }} class="text-xs text-muted-foreground">
                          {t("mobile.bots.members_count", { count: channel().member_bot_ids.length })}
                        </Text>
                      </View>
                      <If when={unread() > 0}>
                        <View class="min-w-5 items-center justify-center rounded-full bg-primary px-1.5 py-0.5">
                          <Text class="text-[10px] font-semibold text-primary-foreground">{String(unread())}</Text>
                        </View>
                      </If>
                      <Icon name="chevron-right" size={16} color={token("muted-foreground")} />
                    </Button>
                  );
                }}
              </Each>
            </View>
          </If>
        </View>
      </Scroll>
    </View>
  );
}
