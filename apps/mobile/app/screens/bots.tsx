import { Scroll, Text, View, signal, token } from "nsh";
import { Button } from "nsh/base";
import { t, type BotProfile, type TeamChannel } from "../../../../packages/client-core";
import { Icon } from "../components/icon";
import type { MobileAppController } from "../connection";

export function BotsScreen(props: {
  controller: MobileAppController;
  onOpenSession: (sessionId: string) => void;
  onOpenChannel: (channelId: string) => void;
}) {
  const { controller } = props;
  const { store } = controller;
  const segment = signal<"bots" | "channels">("bots");

  const startBotChat = (bot: BotProfile) => {
    controller.hapticSelect();
    // Reuse latest existing direct session for this bot if available, else create one.
    const existing = store.sessions().find((s) => s.bot_id === bot.bot_id && !s.channel_id && !s.archived);
    if (existing) {
      store.openSession(existing.id);
      props.onOpenSession(existing.id);
      return;
    }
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
      <View class="border-b border-border px-4 py-2.5">
        <View class="flex-row gap-1.5 rounded-xl bg-muted p-1">
          <Button
            testID="mobile-bots-tab-bots"
            class={segment() === "bots"
              ? "flex-1 items-center rounded-lg bg-background py-2"
              : "flex-1 items-center rounded-lg py-2"}
            onPress={() => {
              controller.hapticSelect();
              segment.set("bots");
            }}
          >
            <Text class={segment() === "bots" ? "text-xs font-medium text-foreground" : "text-xs text-muted-foreground"}>
              {t("mobile.bots.tab_bots")}
            </Text>
          </Button>
          <Button
            testID="mobile-bots-tab-channels"
            class={segment() === "channels"
              ? "flex-1 items-center rounded-lg bg-background py-2"
              : "flex-1 items-center rounded-lg py-2"}
            onPress={() => {
              controller.hapticSelect();
              segment.set("channels");
              void store.loadTeamChannels();
            }}
          >
            <Text class={segment() === "channels" ? "text-xs font-medium text-foreground" : "text-xs text-muted-foreground"}>
              {t("mobile.bots.tab_channels")}
            </Text>
          </Button>
        </View>
      </View>

      <Scroll class="flex-1">
        <View class="gap-2.5 px-4 py-4">
          <If when={segment() === "bots"}>
            <View class="gap-2.5">
              <If when={store.bots().length === 0}>
                <View class="items-center gap-2 py-16">
                  <Icon name="bot" size={32} color={token("muted-foreground")} />
                  <Text class="text-sm text-muted-foreground">{t("mobile.bots.empty_bots")}</Text>
                </View>
              </If>
              <Each of={store.bots()} key={(b) => b.bot_id}>
                {(bot) => (
                  <Button
                    testID={`mobile-bot-row-${bot().bot_id}`}
                    class="flex-row items-center gap-3 rounded-2xl border border-border bg-card px-4 py-3.5"
                    onPress={() => startBotChat(bot())}
                  >
                    <View class="h-10 w-10 items-center justify-center rounded-full bg-primary/15">
                      <Icon name="bot" size={20} color={token("primary")} />
                    </View>
                    <View class="min-w-0 flex-1 gap-0.5">
                      <Text class="truncate text-sm font-medium text-foreground">{bot().name}</Text>
                      <If when={(bot().description || "").length > 0}>
                        <Text class="line-clamp-2 text-xs text-muted-foreground">{bot().description}</Text>
                      </If>
                    </View>
                    <View class="rounded-lg bg-muted px-2.5 py-1">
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
                <View class="items-center gap-2 py-16">
                  <Icon name="users" size={32} color={token("muted-foreground")} />
                  <Text class="text-sm text-muted-foreground">{t("mobile.bots.empty_channels")}</Text>
                </View>
              </If>
              <Each of={store.teamChannels()} key={(c) => c.channel_id}>
                {(channel) => {
                  const unread = () => store.teamUnread()[channel().channel_id] ?? 0;
                  return (
                    <Button
                      testID={`mobile-channel-row-${channel().channel_id}`}
                      class="flex-row items-center gap-3 rounded-2xl border border-border bg-card px-4 py-3.5"
                      onPress={() => openChannel(channel())}
                    >
                      <View class="h-10 w-10 items-center justify-center rounded-full bg-muted">
                        <Icon name="hash" size={18} color={token("foreground")} />
                      </View>
                      <View class="min-w-0 flex-1 gap-0.5">
                        <Text class="truncate text-sm font-medium text-foreground">
                          {channel().name}
                        </Text>
                        <Text class="truncate text-xs text-muted-foreground">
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
