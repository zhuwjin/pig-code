import { View, Text, Scroll, colorScheme, platform, token } from "nsh";
import { Button } from "nsh/base";
import { titleBar } from "nsh/desktop";
import { t } from "../i18n";
import type { UiContext } from "../ui-context";
import { workspaceName } from "../ui-context";
import { BotAvatar } from "./bot-quick-create";
import { Icon } from "./icon";
import { WINDOW_CONTROLS_WIDTH } from "./window-controls";

export function TitleBar(props: UiContext & {
  sidebarVisible: boolean;
  rightPanelShown: boolean;
  terminalVisible: boolean;
  onToggleSidebar: () => void;
  onToggleRight: () => void;
  onToggleTerminal: () => void;
  onOpenThemes: () => void;
  onSaveTheme: () => void;
}) {
  const { store, themeStore } = props;
  const activeChannel = () => store.activeTeamChannel();
  const activeBot = () => (activeChannel() ? null : store.activeBot());
  const botThreads = () => {
    const bot = activeBot();
    return bot ? store.botThreads(bot.bot_id) : [];
  };
  const mainThreadId = () => {
    const bot = activeBot();
    return bot ? (store.mainSessionForBot(bot.bot_id)?.id ?? null) : null;
  };
  return (
    <View
      testID="title-bar"
      desktop={{ windowDrag: true }}
      style={themeStore.styles("title-bar.root", {
        height: titleBar().height || 44,
        paddingLeft: props.sidebarVisible ? 8 : titleBar().left + 8,
        paddingRight: props.rightPanelShown
          ? 8
          : (platform.os === "windows" ? WINDOW_CONTROLS_WIDTH + 4 : titleBar().right + 8),
        borderBottomWidth: 0.5,
      })}
      class={themeStore.classes(
        "title-bar.root",
        "flex-row items-center border-border bg-background",
      )}
    >
      <View class="min-w-0 flex-1 flex-row items-center gap-2">
        <If when={!props.sidebarVisible}>
          <Button
            testID="sidebar-toggle"
            accessibilityLabel={t("title_bar.expand_sidebar")}
            class="h-8 w-8 shrink-0 items-center justify-center rounded-(--radius) hover:bg-muted active:bg-accent"
            onPress={props.onToggleSidebar}
          >
            <Icon size={14} color={token("secondary-foreground")} name="panel-left" />
          </Button>
        </If>
        <If when={activeChannel() !== null}>
          <View testID="title-team-channel" class="min-w-0 flex-1 flex-row items-center gap-2">
            <Icon size={14} color={token("primary")} name="hash" />
            <Text style={{ numberOfLines: 1 }} class="text-sm font-medium text-foreground">
              {activeChannel()!.name}
            </Text>
            <Text class="rounded-full border border-border/70 bg-muted/50 px-2 py-0.5 text-[11px] text-muted-foreground">
              {t("team.header.members_count", { count: String(activeChannel()!.member_bot_ids.length) })}
            </Text>
          </View>
        </If>
        <If when={activeChannel() === null && activeBot() !== null}>
          <View class="min-w-0 flex-1 flex-row items-center gap-1.5">
            <Button
              testID="title-bot-inspector"
              accessibilityLabel={t("bot.inspector.open_for", { name: activeBot()!.name })}
              class="shrink-0 flex-row items-center gap-1.5 rounded-(--radius) px-2 py-1 hover:bg-muted active:bg-accent"
              onPress={() => store.openBotInspector(activeBot()!.bot_id)}
            >
              <BotAvatar bot={activeBot()!} size="sm" />
              <Text style={{ numberOfLines: 1 }} class="max-w-40 text-sm font-medium text-foreground">
                {activeBot()!.name}
              </Text>
              <Icon size={12} color={token("muted-foreground")} name="chevron-right" />
            </Button>
            <If when={botThreads().length > 1}>
              <Scroll horizontal class="min-w-0 flex-1" contentClass="flex-row items-center gap-1">
                <Each of={botThreads()} key={(thread) => thread.id}>
                  {(thread) => {
                    const isMain = () => thread().id === mainThreadId();
                    const isActive = () => store.current() === thread().id;
                    const label = () => isMain()
                      ? t("bot.side_thread.main")
                      : (thread().title || t("bot.side_thread.untitled"));
                    return (
                      <View
                        desktop={{ windowDrag: false }}
                        class={`h-6 shrink-0 flex-row items-center gap-1 rounded-full border px-2 ${isActive() ? "border-primary/40 bg-accent" : "border-border/60 hover:bg-muted"}`}
                      >
                        <Button
                          testID={isMain() ? "bot-thread-main" : `bot-thread-${thread().id}`}
                          class="flex-row items-center gap-1"
                          onPress={() => store.openSession(thread().id)}
                        >
                          <Text
                            style={{ numberOfLines: 1 }}
                            class={`max-w-28 text-xs ${isActive() ? "font-medium text-foreground" : "text-muted-foreground"}`}
                          >
                            {label()}
                          </Text>
                        </Button>
                        <If when={!isMain()}>
                          <Button
                            testID={`bot-thread-close-${thread().id}`}
                            accessibilityLabel={t("bot.side_thread.close")}
                            class="h-4 w-4 items-center justify-center rounded-full hover:bg-foreground/10"
                            onPress={() => store.closeBotSideThread(activeBot()!.bot_id, thread().id)}
                          >
                            <Icon name="x" size={10} color={token("muted-foreground")} />
                          </Button>
                        </If>
                      </View>
                    );
                  }}
                </Each>
              </Scroll>
            </If>
            <Button
              testID="bot-new-side-thread"
              accessibilityLabel={t("bot.side_thread.new")}
              class="h-7 w-7 shrink-0 items-center justify-center rounded-(--radius) hover:bg-muted active:bg-accent"
              onPress={() => store.newBotSideThread(activeBot()!.bot_id)}
            >
              <Icon size={13} color={token("secondary-foreground")} name="plus" />
            </Button>
          </View>
        </If>
        <If when={activeChannel() === null && activeBot() === null}>
          <View class="min-w-0 flex-1 flex-row items-center gap-2">
            <If when={store.activeRemoteDevice() !== null}>
              <View
                testID="title-remote-device-badge"
                class="shrink-0 flex-row items-center gap-1 rounded-full border border-primary/30 bg-primary/10 px-2 py-0.5"
              >
                <Icon size={11} color={token("primary")} name="server" />
                <Text style={{ numberOfLines: 1 }} class="max-w-36 text-[11px] font-medium text-primary">
                  {store.activeRemoteDevice()!.name}
                </Text>
              </View>
            </If>
            <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm text-foreground">
              {store.current()
                ? `${workspaceName(store.cwd())} / ${store.currentTitle()}`
                : "Pig Code v0.1.0"}
            </Text>
          </View>
        </If>
      </View>
      <View class="shrink-0 flex-row items-center gap-1">
        <Button
          testID={colorScheme() === "dark" ? "appearance-dark" : "appearance-light"}
          accessibilityLabel={t("title_bar.toggle_theme")}
          class="h-8 w-8 items-center justify-center rounded-(--radius) hover:bg-muted active:bg-accent"
          onPress={() => {
            themeStore.setMode(colorScheme() === "dark" ? "light" : "dark");
            props.onSaveTheme();
          }}
        >
          <Icon size={14} color={token("secondary-foreground")} name={colorScheme() === "dark" ? "sun" : "moon"} />
        </Button>
        <Button
          testID="title-theme-settings"
          accessibilityLabel={t("title_bar.appearance_settings")}
          class="h-8 w-8 items-center justify-center rounded-(--radius) hover:bg-muted active:bg-accent"
          onPress={props.onOpenThemes}
        >
          <Icon size={14} color={token("secondary-foreground")} name="settings" />
        </Button>
        <Button
          testID="terminal-toggle"
          selected={props.terminalVisible}
          accessibilityLabel={t(props.terminalVisible ? "title_bar.close_terminal" : "title_bar.open_terminal")}
          class="h-8 w-8 items-center justify-center rounded-(--radius) hover:bg-muted selected:bg-accent active:bg-accent"
          onPress={props.onToggleTerminal}
        >
          <Icon size={14} color={token("secondary-foreground")} name="square-terminal" />
        </Button>
        <If when={!props.rightPanelShown}>
          <Button
            testID="right-panel-toggle"
            accessibilityLabel={t("title_bar.open_right_panel")}
            class="h-8 w-8 items-center justify-center rounded-(--radius) hover:bg-muted active:bg-accent"
            onPress={props.onToggleRight}
          >
            <Icon size={14} color={token("secondary-foreground")} name="panel-right-open" />
          </Button>
        </If>
      </View>
    </View>
  );
}
