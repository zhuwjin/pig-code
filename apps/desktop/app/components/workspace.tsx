import { platform, signal, Text, token, View } from "nsh";
import { Button } from "nsh/base";
import { t } from "../i18n";
import type { UiContext } from "../ui-context";
import { Composer } from "./composer";
import { EmptyWorkspace } from "./hero";
import { Icon } from "./icon";
import { MessageList } from "./messages";
import { NeedsYouWorkspace } from "./needs-you-workspace";
import { RoutinesWorkspace } from "./routines-workspace";
import { TasksWorkspace } from "./tasks-workspace";
import { TeamWorkspace } from "./team-workspace";

export function Workspace(props: UiContext) {
  const { store } = props;
  const composerHeight = signal(0);
  const tasksOpen = () => store.tasksWorkspaceOpen();
  const routinesOpen = () => store.routinesWorkspaceOpen();
  const needsYouOpen = () => store.needsYouOpen();
  const activeChannel = () => (tasksOpen() || routinesOpen() || needsYouOpen() ? null : store.activeTeamChannel());
  const items = () => {
    const id = store.current();
    return id ? (store.items()[id] ?? []) : [];
  };
  const error = () => {
    const id = store.current();
    return (id && store.errors()[id]) || store.globalError();
  };
  const setupBanner = () => {
    const banner = store.botSetupBanner();
    if (!banner) return null;
    const activeBot = store.activeBot();
    return activeBot?.bot_id === banner.botId ? banner : null;
  };
  const dispatchState = () => {
    const id = store.current();
    if (!id) return null;
    const state = store.dispatchStates()[id];
    return state?.provenance ? state : null;
  };
  const hero = () => {
    const id = store.current();
    return items().length === 0 && !(id && store.running()[id]);
  };
  const nativeGlass = () =>
    props.themeStore.windowGlass() &&
    !props.themeStore.background() &&
    (platform.os === "windows" || platform.os === "macos");
  return (
    <View class={`relative min-h-0 min-w-0 flex-1 ${nativeGlass() ? "bg-transparent" : "bg-background"}`}>
      <If when={needsYouOpen()}>
        <NeedsYouWorkspace {...props} />
      </If>
      <If when={!needsYouOpen() && tasksOpen()}>
        <TasksWorkspace {...props} />
      </If>
      <If when={!needsYouOpen() && !tasksOpen() && routinesOpen()}>
        <RoutinesWorkspace {...props} />
      </If>
      <If when={!needsYouOpen() && !tasksOpen() && !routinesOpen() && activeChannel() !== null}>
        <TeamWorkspace {...props} channel={activeChannel()!} />
      </If>
      <If when={!needsYouOpen() && !tasksOpen() && !routinesOpen() && activeChannel() === null}>
      <If when={dispatchState() !== null}>
        <View class="shrink-0 px-4 pt-2">
          <View
            testID="dispatch-supervision-banner"
            class={`mx-auto w-full max-w-3xl flex-row items-center gap-2 rounded-lg border px-3 py-1.5 ${
              dispatchState()!.human_taken_over
                ? "border-border bg-muted/50"
                : "border-primary/30 bg-primary/10"
            }`}
          >
            <Icon
              name="waypoints"
              size={13}
              color={token(dispatchState()!.human_taken_over ? "muted-foreground" : "primary")}
            />
            <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-foreground">
              {t(
                dispatchState()!.human_taken_over
                  ? "needs_you.supervision.taken_over"
                  : "needs_you.supervision.active",
                {
                  bot:
                    dispatchState()!.provenance!.origin_bot_name
                    ?? dispatchState()!.provenance!.origin_bot_id
                    ?? t("notifications.default_session_name"),
                },
              )}
              {dispatchState()!.provenance!.task_summary
                ? ` · ${dispatchState()!.provenance!.task_summary}`
                : ""}
            </Text>
            <Button
              testID="dispatch-open-parent"
              class="shrink-0 rounded-(--radius) border border-border bg-background px-2 py-0.5 hover:bg-accent"
              onPress={() => store.openSession(dispatchState()!.provenance!.origin_session_id)}
            >
              <Text class="text-[11px] text-foreground">{t("needs_you.supervision.open_parent")}</Text>
            </Button>
            <If when={!dispatchState()!.human_taken_over}>
              <Button
                testID="dispatch-take-over"
                class="shrink-0 rounded-(--radius) bg-primary px-2 py-0.5 hover:opacity-90"
                onPress={() => void store.takeOverDispatch(store.current())}
              >
                <Text class="text-[11px] font-medium text-primary-foreground">
                  {t("needs_you.supervision.take_over")}
                </Text>
              </Button>
            </If>
          </View>
        </View>
      </If>
      <If when={setupBanner() !== null}>
        <View class="shrink-0 px-4 pt-2">
          <View
            testID="bot-setup-banner"
            class="mx-auto w-full max-w-3xl flex-row items-center gap-2 rounded-lg border border-primary/30 bg-primary/10 px-3 py-2"
          >
            <Icon name="sparkles" size={14} color={token("primary")} />
            <Text class="min-w-0 flex-1 text-xs text-foreground">
              {t("bot.setup.updated_banner", { name: setupBanner()!.botName })}
            </Text>
            <Button
              testID="bot-setup-undo"
              class="flex-row items-center gap-1 rounded-(--radius) border border-border bg-background px-2 py-1 hover:bg-accent"
              onPress={() => {
                const current = setupBanner();
                if (current) store.undoBotPrompt(current.botId);
              }}
            >
              <Icon name="undo-2" size={11} color={token("foreground")} />
              <Text class="text-xs font-medium text-foreground">{t("bot.setup.undo")}</Text>
            </Button>
            <Button
              testID="bot-setup-inspector"
              class="rounded-(--radius) border border-border bg-background px-2 py-1 hover:bg-accent"
              onPress={() => {
                const current = setupBanner();
                if (current) store.openBotInspector(current.botId);
              }}
            >
              <Text class="text-xs text-foreground">{t("bot.inspector.open")}</Text>
            </Button>
            <Button
              testID="bot-setup-dismiss"
              accessibilityLabel={t("common.cancel")}
              class="h-6 w-6 items-center justify-center rounded-(--radius) hover:bg-foreground/10"
              onPress={() => store.dismissBotSetupBanner()}
            >
              <Icon name="x" size={12} color={token("muted-foreground")} />
            </Button>
          </View>
        </View>
      </If>
      <If when={error()}>
        <View class="mx-auto mt-3 flex-row items-start gap-2 max-w-3xl rounded-(--radius) bg-destructive/10 px-3 py-2">
          <Text style={{ userSelect: "text" }} class="min-w-0 flex-1 text-sm text-destructive">{error()}</Text>
          <Button
            testID="workspace-error-dismiss"
            accessibilityLabel={t("common.close")}
            class="h-5 w-5 shrink-0 items-center justify-center rounded hover:bg-destructive/20"
            onPress={() => store.dismissError(store.current())}
          >
            <Icon name="x" size={12} color={token("destructive")} />
          </Button>
        </View>
      </If>
      <If when={!hero()}>
        <MessageList {...props} items={items()} navFoot={composerHeight()} />
        <Composer {...props} onHeightChange={(height) => composerHeight.set(height)} />
      </If>
      <If when={hero()}><EmptyWorkspace {...props} /></If>
      </If>
    </View>
  );
}
