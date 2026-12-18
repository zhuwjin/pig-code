import { List, Text, View, keyboardFrame, safeArea, signal, token } from "nsh";
import { Button, Input } from "nsh/base";
import { isAvailable as hasMobileSystemBar } from "nsh/mobile";
import { t, type TeamMessage } from "../../../../packages/client-core";
import { Icon } from "../components/icon";
import { MarkdownView } from "../components/markdown";
import type { MobileAppController } from "../connection";

export function ChannelChatScreen(props: {
  controller: MobileAppController;
  channelId: string;
}) {
  const { controller, channelId } = props;
  const { store } = controller;
  const draft = signal("");

  const channel = () => store.teamChannels().find((c) => c.channel_id === channelId);
  const messages = () => store.teamMessages()[channelId] ?? [];
  const streams = () => {
    const map = store.teamStreams()[channelId] ?? {};
    return Object.values(map).filter((s) => s.running);
  };

  const handleSend = () => {
    const text = draft().trim();
    if (!text) return;
    controller.hapticImpact("light");
    draft.set("");
    void store.sendTeamMessage(channelId, text);
  };

  const kbHeight = () => keyboardFrame().height;
  const bottomInset = () => (kbHeight() > 0 ? kbHeight() : Math.max(8, safeArea().bottom));

  return (
    <View testID="mobile-channel-chat" class="flex-1 bg-background" style={{ paddingBottom: bottomInset() }}>
      <List<TeamMessage>
        class="flex-1"
        contentClass="pt-2 pb-2"
        contentStyle={hasMobileSystemBar ? { paddingTop: safeArea().top + 8, paddingBottom: 8 } : undefined}
        each={messages()}
        keyExtractor={(m) => m.message_id}
        initialScrollAtEnd
      >
        {(msg) => {
          const isUser = () => msg().sender_kind === "human";
          return (
            <View class="px-4 py-1.5">
              <If when={isUser()}>
                <View class="items-end">
                  <View class="max-w-[85%] rounded-2xl bg-accent px-3.5 py-2.5">
                    <Text style={{ userSelect: "text" }} class="text-sm leading-6 text-foreground">
                      {msg().content}
                    </Text>
                  </View>
                </View>
              </If>
              <If when={!isUser()}>
                <View class="gap-1.5 py-0.5">
                  <View class="flex-row items-center gap-1.5">
                    <Icon name="bot" size={13} color={token("muted-foreground")} />
                    <Text class="text-xs font-semibold text-foreground">{msg().sender_name}</Text>
                  </View>
                  <MarkdownView markdown={msg().content} />
                </View>
              </If>
            </View>
          );
        }}
      </List>

      {/* Active streaming bots */}
      <If when={streams().length > 0}>
        <View class="mx-4 mb-2 gap-1.5">
          <Each of={streams()} key={(s) => s.bot_id}>
            {(stream) => (
              <View class="gap-1.5 rounded-2xl border border-border bg-tool-surface px-3.5 py-2.5">
                <View class="flex-row items-center gap-1.5">
                  <Icon name="loader-circle" size={12} class="animate-spin" color={token("muted-foreground")} />
                  <Text class="text-xs font-medium text-foreground">
                    {`${stream().bot_name}${stream().tool_status ? ` · ${stream().tool_status}` : ""}`}
                  </Text>
                </View>
                <If when={stream().text.length > 0}>
                  <MarkdownView markdown={stream().text} streaming />
                </If>
              </View>
            )}
          </Each>
        </View>
      </If>

      {/* Elevated Composer */}
      <View class="mx-3 mt-1 flex-row items-end gap-2 rounded-3xl border border-border bg-composer px-3 py-2">
        <Input
          testID="mobile-channel-input"
          value={draft()}
          multiline
          placeholder={t("mobile.bots.channel_placeholder", { channel: channel()?.name ?? channelId })}
          onChange={({ value }) => draft.set(value)}
          class="max-h-28 min-h-8 flex-1 bg-transparent px-1.5 py-1 text-sm leading-5 text-foreground"
        />
        <Button
          testID="mobile-channel-send"
          disabled={draft().trim().length === 0}
          class="h-8 w-8 shrink-0 items-center justify-center rounded-full bg-primary disabled:opacity-35"
          onPress={handleSend}
        >
          <Icon name="arrow-up" size={16} color={token("primary-foreground")} />
        </Button>
      </View>
    </View>
  );
}
