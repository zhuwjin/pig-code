import { View, Text, Scroll, type ScrollRef, computed, effect, openUrl, platform, reduceMotion, signal, token, type JSX } from "nsh";
import { Button, Dialog, Input, Menu, MenuItem, Select } from "nsh/base";
import { titleBar } from "nsh/desktop";
import { DIALOG_BACKDROP_BLUR_STYLE, FLOATING_GLASS_STYLE, POPUP_MOTION_CLASS, popupGlassProps } from "../ui/glass";
import { desktopAppVersion } from "../app-version";
import { t } from "../i18n";
import type { UiContext } from "../ui-context";
import { sessionWorkspacePath, workspaceName } from "../ui-context";
import { BotAvatar, GroupAvatarStack } from "./bot-avatar";
import { Icon } from "./icon";
import { SkinSurfaceDecorators, SkinTitleBarWidgets, hasCustomBackground } from "./skin-surface";
import { TITLE_BAR_HEIGHT, WINDOW_CONTROLS_WIDTH } from "./window-controls";

const ADD_BUTTON_RESERVE = 34;
const ARROWS_RESERVE = 46;

function OrcaTabStrip(props: {
  testID: string;
  tabCount: number;
  addTestID: string;
  addLabel: string;
  onAdd: () => void;
  children: JSX.Element;
}) {
  const stripWidth = signal(0);
  const contentWidth = signal(0);
  const rawScrollX = signal(0);
  let scrollRef: ScrollRef | undefined;
  let prevTabCount = props.tabCount;

  const isOverflowing = () =>
    stripWidth() > ADD_BUTTON_RESERVE && contentWidth() > stripWidth() - ADD_BUTTON_RESERVE;
  const maxScrollWidth = () =>
    Math.max(40, stripWidth() - ADD_BUTTON_RESERVE - (isOverflowing() ? ARROWS_RESERVE : 0));
  const useBoundedWidth = () => stripWidth() > ADD_BUTTON_RESERVE && contentWidth() > 0;
  const scrollWidth = () => Math.min(contentWidth(), maxScrollWidth());
  const maxScrollOffset = () => Math.max(0, contentWidth() - scrollWidth());
  const scrollX = computed(() => Math.min(rawScrollX(), maxScrollOffset()));
  const canScrollLeft = () => scrollX() > 2;
  const canScrollRight = () => scrollX() < maxScrollOffset() - 2;

  const scrollBy = (dx: number, animated: boolean) => {
    const maxOffset = maxScrollOffset();
    if (maxOffset <= 0) return;
    const next = Math.max(0, Math.min(maxOffset, scrollX() + dx));
    rawScrollX.set(next);
    scrollRef?.scrollTo({ x: next, y: 0, animated });
  };

  effect(() => {
    const count = props.tabCount;
    if (count > prevTabCount) {
      requestAnimationFrame(() => {
        scrollRef?.scrollToEnd({ animated: true });
      });
    }
    prevTabCount = count;
  });

  return (
    <View
      testID={props.testID}
      class="h-full min-w-0 flex-1 flex-row items-center"
      onLayout={({ bounds }) => {
        const w = Math.floor(bounds.size.width);
        if (w > 0 && w !== stripWidth()) stripWidth.set(w);
      }}
    >
      <If when={isOverflowing()}>
        <View desktop={{ windowDrag: false }} class="h-full shrink-0 flex-row items-center border-r border-border/60 px-0.5">
          <Button
            testID={`${props.testID}-scroll-left`}
            disabled={!canScrollLeft()}
            class="h-6 w-5 items-center justify-center rounded-(--radius) hover:bg-muted active:bg-accent disabled:opacity-25"
            onPress={() => scrollBy(-200, true)}
          >
            <Icon size={12} color={token("muted-foreground")} name="chevron-left" />
          </Button>
        </View>
      </If>
      <Scroll
        ref={(el) => { scrollRef = el; }}
        horizontal
        scrollbar={false}
        class={useBoundedWidth() ? "h-full shrink-0" : "h-full min-w-0 flex-1"}
        style={useBoundedWidth() ? { width: scrollWidth() } : undefined}
        contentClass="h-full flex-row items-center"
        desktop={{ windowDrag: true }}
        onScroll={(e) => {
          const x = Math.max(0, Math.round(e.offset.x));
          if (x !== rawScrollX()) rawScrollX.set(x);
        }}
        onWheel={(e) => {
          if (!isOverflowing()) return;
          if (Math.abs(e.delta.y) <= Math.abs(e.delta.x)) return;
          const step = e.deltaMode === "lines" ? e.delta.y * 40 : e.delta.y;
          if (step !== 0) scrollBy(step, false);
        }}
      >
        <View
          class="h-full flex-row items-center"
          onLayout={({ bounds }) => {
            const w = Math.ceil(bounds.size.width);
            if (w > 0 && w !== contentWidth()) contentWidth.set(w);
          }}
        >
          {props.children}
        </View>
      </Scroll>
      <If when={isOverflowing()}>
        <View desktop={{ windowDrag: false }} class="h-full shrink-0 flex-row items-center border-l border-border/60 px-0.5">
          <Button
            testID={`${props.testID}-scroll-right`}
            disabled={!canScrollRight()}
            class="h-6 w-5 items-center justify-center rounded-(--radius) hover:bg-muted active:bg-accent disabled:opacity-25"
            onPress={() => scrollBy(200, true)}
          >
            <Icon size={12} color={token("muted-foreground")} name="chevron-right" />
          </Button>
        </View>
      </If>
      <View desktop={{ windowDrag: false }} class="ml-1 shrink-0">
        <Button
          testID={props.addTestID}
          accessibilityLabel={props.addLabel}
          class="h-7 w-7 items-center justify-center rounded-(--radius) hover:bg-muted active:bg-accent"
          onPress={props.onAdd}
        >
          <Icon size={14} color={token("muted-foreground")} name="plus" />
        </Button>
      </View>
    </View>
  );
}

export function TitleBar(props: UiContext & {
  sidebarVisible: boolean;
  settingsVisible?: boolean;
  rightPanelShown: boolean;
  terminalVisible: boolean;
  onToggleSidebar: () => void;
  onToggleRight: () => void;
  onToggleTerminal: () => void;
}) {
  const { store, themeStore } = props;
  const branchMenuOpen = signal(false);
  const inSettings = () => Boolean(props.settingsVisible);
  const tasksOpen = () => !inSettings() && store.tasksWorkspaceOpen();
  const routinesOpen = () => !inSettings() && store.routinesWorkspaceOpen();
  const needsYouOpen = () => !inSettings() && store.needsYouOpen();
  const activeChannel = () => (inSettings() || tasksOpen() || routinesOpen() || needsYouOpen() ? null : store.activeTeamChannel());
  const teamThreads = () => {
    const ch = activeChannel();
    return ch ? (store.teamThreads()[ch.channel_id] ?? []) : [];
  };
  const activeChannelMembers = () => {
    const ch = activeChannel();
    if (!ch) return [];
    return ch.member_bot_ids.map((id) => store.botById(id) ?? { bot_id: id, name: id });
  };
  const activeBot = () => (inSettings() || tasksOpen() || routinesOpen() || needsYouOpen() || activeChannel() ? null : store.activeBot());
  const botThreads = () => {
    const bot = activeBot();
    return bot ? store.botThreads(bot.bot_id) : [];
  };
  const mainThreadId = () => {
    const bot = activeBot();
    return bot ? (store.mainSessionForBot(bot.bot_id)?.id ?? null) : null;
  };
  const botSideThreads = () => {
    const mainId = mainThreadId();
    return botThreads().filter((thread) => thread.id !== mainId);
  };
  const isMainBotActive = () => store.current() === null || store.current() === mainThreadId();
  const isBotTabStrip = () => activeChannel() !== null || activeBot() !== null;
  const currentSessionMeta = () => {
    const sid = store.current();
    return sid ? (store.sessions().find((session) => session.id === sid) ?? null) : null;
  };
  const samePath = (a: string | null | undefined, b: string | null | undefined) => {
    if (!a || !b) return false;
    const norm = (value: string) => value.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
    return norm(a) === norm(b);
  };
  const activeWorktreeBranch = () => currentSessionMeta()?.worktree_branch?.trim() || null;
  const activeBranch = () => {
    const wtBranch = activeWorktreeBranch();
    if (wtBranch) return wtBranch;
    const git = store.gitStatus();
    if (!git?.is_git || !git.branch?.trim()) return null;
    return samePath(git.cwd, store.cwd()) ? git.branch.trim() : null;
  };
  const syncAhead = () => {
    const git = store.gitStatus();
    return git?.is_git && samePath(git.cwd, store.cwd()) ? (git.ahead ?? 0) : 0;
  };
  const syncBehind = () => {
    const git = store.gitStatus();
    return git?.is_git && samePath(git.cwd, store.cwd()) ? (git.behind ?? 0) : 0;
  };
  const createBranchOpen = signal(false);
  const newBranchName = signal("");
  const newBranchBase = signal("__head__");
  const submitCreateBranch = async () => {
    const name = newBranchName().trim();
    if (!name || store.gitActionBusy()) return;
    const base = newBranchBase() === "__head__" ? null : newBranchBase();
    const created = await store.gitCreateBranch(name, base);
    if (created) {
      createBranchOpen.set(false);
      newBranchName.set("");
      newBranchBase.set("__head__");
    }
  };
  return (
    <View
      testID="title-bar"
      desktop={{ windowDrag: true }}
      style={themeStore.styles("title-bar.root", {
        height: titleBar().height || TITLE_BAR_HEIGHT,
        paddingLeft: props.sidebarVisible ? (isBotTabStrip() ? 0 : 8) : titleBar().left + 6,
        paddingRight: props.rightPanelShown
          ? 4
          : (platform.os === "windows" ? WINDOW_CONTROLS_WIDTH + 2 : titleBar().right + 4),
        borderBottomWidth: 0.5,
      })}
      class={themeStore.classes(
        "title-bar.root",
        `relative flex-row items-center border-border ${
          themeStore.windowGlass() && !hasCustomBackground(props) && (platform.os === "windows" || platform.os === "macos")
            ? "bg-transparent"
            : "bg-background"
        }`,
      )}
    >
      <SkinSurfaceDecorators ui={props} target="title-bar" layer="behind" />
      <View class={`h-full min-w-0 flex-1 flex-row items-center ${isBotTabStrip() ? "" : "gap-1.5"}`}>
        <If when={!props.sidebarVisible}>
          <Button
            testID="sidebar-toggle"
            accessibilityLabel={t("title_bar.expand_sidebar")}
            class={`h-7 w-7 shrink-0 items-center justify-center rounded-(--radius) hover:bg-muted active:bg-accent ${isBotTabStrip() ? "mr-1" : ""}`}
            onPress={props.onToggleSidebar}
          >
            <Icon size={13} color={token("secondary-foreground")} name="panel-left" />
          </Button>
        </If>
        <If when={activeChannel() !== null}>
          <OrcaTabStrip
            testID="title-team-channel"
            tabCount={1 + teamThreads().length}
            addTestID="team-new-thread"
            addLabel={t("team.thread.new")}
            onAdd={() => void store.createTeamThread(activeChannel()!.channel_id)}
          >
            <View
              desktop={{ windowDrag: false }}
              class={`relative h-full min-w-[108px] max-w-[172px] shrink-0 flex-row items-center border-r border-border/60 ${
                store.activeTeamThreadId() === null ? "bg-accent/65" : "hover:bg-muted/40"
              }`}
            >
              <Button
                testID="team-thread-main"
                class="h-full flex-1 flex-row items-center gap-1.5 px-2.5"
                onPress={() => void store.openTeamChannel(activeChannel()!.channel_id, null)}
              >
                <GroupAvatarStack members={activeChannelMembers()} size={18} />
                <Text
                  style={{ numberOfLines: 1 }}
                  class={`min-w-0 flex-1 text-left text-[13px] font-semibold ${
                    store.activeTeamThreadId() === null ? "text-foreground" : "text-muted-foreground"
                  }`}
                >
                  {activeChannel()!.name}
                </Text>
              </Button>
              <If when={store.activeTeamThreadId() === null}>
                <View
                  style={{ pointerEvents: "none" }}
                  class="absolute inset-x-0 bottom-0 h-[2px] bg-primary"
                />
              </If>
            </View>
            <Each of={teamThreads()} key={(thr) => thr.thread_id}>
              {(thr) => {
                const isActive = () => store.activeTeamThreadId() === thr().thread_id;
                const label = () => thr().title.trim() || t("team.thread.untitled");
                return (
                  <View
                    desktop={{ windowDrag: false }}
                    class={`relative h-full min-w-[96px] max-w-[160px] shrink-0 flex-row items-center border-r border-border/60 ${
                      isActive() ? "bg-accent/65" : "hover:bg-muted/40"
                    }`}
                  >
                    <Button
                      testID={`team-thread-${thr().thread_id}`}
                      class="h-full min-w-0 flex-1 flex-row items-center gap-1.5 pl-2.5 pr-1"
                      onPress={() => void store.openTeamChannel(activeChannel()!.channel_id, thr().thread_id)}
                    >
                      <GroupAvatarStack members={activeChannelMembers()} size={16} />
                      <Text
                        style={{ numberOfLines: 1 }}
                        class={`min-w-0 flex-1 text-left text-[13px] ${
                          isActive() ? "text-foreground" : "text-muted-foreground"
                        }`}
                      >
                        {label()}
                      </Text>
                    </Button>
                    <Button
                      testID={`team-thread-close-${thr().thread_id}`}
                      accessibilityLabel={t("team.thread.delete")}
                      class="mr-1 h-4 w-4 shrink-0 items-center justify-center rounded hover:bg-foreground/10"
                      onPress={() => void store.deleteTeamThread(activeChannel()!.channel_id, thr().thread_id)}
                    >
                      <Icon name="x" size={10} color={token("muted-foreground")} />
                    </Button>
                    <If when={isActive()}>
                      <View
                        style={{ pointerEvents: "none" }}
                        class="absolute inset-x-0 bottom-0 h-[2px] bg-primary"
                      />
                    </If>
                  </View>
                );
              }}
            </Each>
          </OrcaTabStrip>
        </If>
        <If when={activeChannel() === null && activeBot() !== null}>
          <OrcaTabStrip
            testID="title-bot-tabs"
            tabCount={1 + botSideThreads().length}
            addTestID="bot-new-side-thread"
            addLabel={t("bot.side_thread.new")}
            onAdd={() => store.newBotSideThread(activeBot()!.bot_id)}
          >
            <View
              desktop={{ windowDrag: false }}
              class={`relative h-full min-w-[108px] max-w-[164px] shrink-0 flex-row items-center border-r border-border/60 ${
                isMainBotActive() ? "bg-accent/65" : "hover:bg-muted/40"
              }`}
            >
              <Button
                testID="bot-thread-main"
                class="h-full flex-1 flex-row items-center gap-1.5 px-2.5"
                onPress={() => {
                  const id = mainThreadId();
                  if (id) store.openSession(id);
                  else store.newTaskForBot(activeBot()!.bot_id);
                }}
              >
                <BotAvatar bot={activeBot()!} size="xs" />
                <Text
                  style={{ numberOfLines: 1 }}
                  class={`min-w-0 flex-1 text-left text-[13px] font-semibold ${
                    isMainBotActive() ? "text-foreground" : "text-muted-foreground"
                  }`}
                >
                  {t("bot.side_thread.main")}
                </Text>
              </Button>
              <If when={isMainBotActive()}>
                <View
                  style={{ pointerEvents: "none" }}
                  class="absolute inset-x-0 bottom-0 h-[2px] bg-primary"
                />
              </If>
            </View>
            <Each of={botSideThreads()} key={(thread) => thread.id}>
              {(thread) => {
                const isActive = () => store.current() === thread().id;
                const label = () => thread().title || t("bot.side_thread.untitled");
                return (
                  <View
                    desktop={{ windowDrag: false }}
                    class={`relative h-full min-w-[96px] max-w-[160px] shrink-0 flex-row items-center border-r border-border/60 ${
                      isActive() ? "bg-accent/65" : "hover:bg-muted/40"
                    }`}
                  >
                    <Button
                      testID={`bot-thread-${thread().id}`}
                      class="h-full min-w-0 flex-1 flex-row items-center gap-1.5 pl-2.5 pr-1"
                      onPress={() => store.openSession(thread().id)}
                    >
                      <BotAvatar bot={activeBot()!} size="xs" />
                      <Text
                        style={{ numberOfLines: 1 }}
                        class={`min-w-0 flex-1 text-left text-[13px] ${
                          isActive() ? "text-foreground" : "text-muted-foreground"
                        }`}
                      >
                        {label()}
                      </Text>
                    </Button>
                    <Button
                      testID={`bot-thread-close-${thread().id}`}
                      accessibilityLabel={t("bot.side_thread.close")}
                      class="mr-1 h-4 w-4 shrink-0 items-center justify-center rounded hover:bg-foreground/10"
                      onPress={() => store.closeBotSideThread(activeBot()!.bot_id, thread().id)}
                    >
                      <Icon name="x" size={10} color={token("muted-foreground")} />
                    </Button>
                    <If when={isActive()}>
                      <View
                        style={{ pointerEvents: "none" }}
                        class="absolute inset-x-0 bottom-0 h-[2px] bg-primary"
                      />
                    </If>
                  </View>
                );
              }}
            </Each>
          </OrcaTabStrip>
        </If>
        <If when={needsYouOpen()}>
          <View testID="title-needs-you-workspace" class="min-w-0 flex-1 flex-row items-center gap-2">
            <Icon size={14} color={token("warning")} name="inbox" />
            <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm font-medium text-foreground">
              {t("needs_you.title")}
            </Text>
          </View>
        </If>
        <If when={!needsYouOpen() && tasksOpen()}>
          <View testID="title-tasks-workspace" class="min-w-0 flex-1 flex-row items-center gap-2">
            <Icon size={14} color={token("primary")} name="list-checks" />
            <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm font-medium text-foreground">
              {t("team.tasks.title")}
            </Text>
          </View>
        </If>
        <If when={!needsYouOpen() && !tasksOpen() && routinesOpen()}>
          <View testID="title-routines-workspace" class="min-w-0 flex-1 flex-row items-center gap-2">
            <Icon size={14} color={token("primary")} name="clock" />
            <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm font-medium text-foreground">
              {t("routines.workspace.title")}
            </Text>
          </View>
        </If>
        <If when={inSettings()}>
          <View class="min-w-0 flex-1 flex-row items-center gap-2">
            <Text style={{ numberOfLines: 1 }} class="min-w-0 shrink text-sm text-foreground">
              {`Pig Code v${desktopAppVersion()}`}
            </Text>
          </View>
        </If>
        <If when={!inSettings() && !needsYouOpen() && !tasksOpen() && !routinesOpen() && activeChannel() === null && activeBot() === null}>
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
            <Text style={{ numberOfLines: 1 }} class="min-w-0 shrink text-sm text-foreground">
              {store.current()
                ? `${workspaceName(currentSessionMeta() ? sessionWorkspacePath(currentSessionMeta()!) : store.cwd())} / ${store.currentTitle()}`
                : `Pig Code v${desktopAppVersion()}`}
            </Text>
            <If when={store.current() !== null && activeBranch() !== null}>
              <Menu
                open={branchMenuOpen()}
                onOpenChange={({ open }) => {
                  branchMenuOpen.set(open);
                  if (open) store.refreshGitInfo();
                }}
                placement="bottom"
                align="start"
                {...popupGlassProps("menu")}
                popupClass={`w-60 overflow-hidden rounded-xl border border-border/80 bg-popover p-1 shadow-lg ${POPUP_MOTION_CLASS}`}
                trigger={
                  <View
                    role="button"
                    testID="title-branch-badge"
                    accessibilityLabel={t("right_panel.git.switch_branch")}
                    class={`shrink-0 flex-row items-center gap-1 rounded-full border px-2 py-0.5 hover:bg-accent ${
                      activeWorktreeBranch()
                        ? "border-primary/35 bg-primary/10"
                        : "border-border bg-muted/40"
                    }`}
                  >
                    <Icon
                      size={11}
                      color={activeWorktreeBranch() ? token("primary") : token("muted-foreground")}
                      name="git-branch"
                    />
                    <If when={Boolean(activeWorktreeBranch())}>
                      <Text class="text-[10px] font-semibold text-primary">
                        {t("right_panel.worktree.badge_short")}
                      </Text>
                    </If>
                    <Text
                      style={{ numberOfLines: 1 }}
                      class={`max-w-44 font-mono text-[11px] ${
                        activeWorktreeBranch() ? "text-primary" : "text-muted-foreground"
                      }`}
                    >
                      {activeBranch()!}
                    </Text>
                    <If when={syncAhead() > 0 || syncBehind() > 0}>
                      <Text
                        testID="title-branch-sync"
                        class="shrink-0 font-mono text-[10px] text-muted-foreground"
                        style={{ fontVariant: ["tabular-nums"] }}
                      >
                        {`${syncAhead() > 0 ? `↑${syncAhead()}` : ""}${syncAhead() > 0 && syncBehind() > 0 ? " " : ""}${syncBehind() > 0 ? `↓${syncBehind()}` : ""}`}
                      </Text>
                    </If>
                    <Icon size={10} color={token("muted-foreground")} name="chevron-down" />
                  </View>
                }
              >
                <View class="flex-row items-center justify-between gap-2 px-2 py-1">
                  <Text class="text-[11px] font-medium text-muted-foreground">
                    {t("right_panel.git.switch_branch")}
                  </Text>
                  <Button
                    testID="title-branch-create-open"
                    class="flex-row items-center gap-1 rounded px-1.5 py-0.5 hover:bg-accent"
                    onPress={() => {
                      branchMenuOpen.set(false);
                      newBranchName.set("");
                      newBranchBase.set("__head__");
                      createBranchOpen.set(true);
                    }}
                  >
                    <Icon size={11} color={token("primary")} name="plus" />
                    <Text class="text-[11px] font-medium text-primary">
                      {t("right_panel.git.new_branch")}
                    </Text>
                  </Button>
                </View>
                <If when={store.gitBranches().length === 0}>
                  <Text class="px-2 py-1.5 text-xs text-muted-foreground">
                    {t("right_panel.git.no_branches")}
                  </Text>
                </If>
                <Scroll class="max-h-60">
                  <Each of={store.gitBranches()} key={(branch) => branch}>
                    {(branch) => {
                      const isCurrent = () => branch() === activeBranch();
                      return (
                        <MenuItem
                          testID={`title-branch-option-${branch()}`}
                          onSelect={() => {
                            branchMenuOpen.set(false);
                            if (!isCurrent()) store.checkoutBranch(branch());
                          }}
                          class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1.5 hover:bg-accent"
                        >
                          <Icon
                            size={11}
                            color={isCurrent() ? token("primary") : token("muted-foreground")}
                            name={isCurrent() ? "check" : "git-branch"}
                          />
                          <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 font-mono text-xs text-foreground">
                            {branch()}
                          </Text>
                        </MenuItem>
                      );
                    }}
                  </Each>
                </Scroll>
              </Menu>
            </If>
            <If when={store.gitPrStatus()}>
              {(activePr) => {
                const stateUpper = () => (activePr().state || "").toUpperCase();
                const prTone = () =>
                  stateUpper() === "MERGED"
                    ? "border-primary/35 bg-primary/10 text-primary"
                    : stateUpper() === "CLOSED"
                      ? "border-border bg-muted/60 text-muted-foreground"
                      : activePr().isDraft
                        ? "border-border bg-muted/40 text-muted-foreground"
                        : activePr().checksFailed > 0
                          ? "border-destructive/35 bg-destructive/10 text-destructive"
                          : activePr().checksPending > 0
                            ? "border-warning/35 bg-warning/10 text-warning"
                            : "border-success/35 bg-success/10 text-success";
                const prColor = () =>
                  stateUpper() === "MERGED"
                    ? token("primary")
                    : stateUpper() === "CLOSED" || activePr().isDraft
                      ? token("muted-foreground")
                      : activePr().checksFailed > 0
                        ? token("destructive")
                        : activePr().checksPending > 0
                          ? token("warning")
                          : token("success");
                const prLabel = () => {
                  const base =
                    activePr().checksTotal > 0
                      ? t("right_panel.git.pr_checks", {
                          number: activePr().number,
                          passed: activePr().checksPassed,
                          total: activePr().checksTotal,
                        })
                      : t("right_panel.git.pr_badge", { number: activePr().number });
                  if (stateUpper() === "MERGED") return `${base} · ${t("right_panel.git.pr_merged")}`;
                  if (stateUpper() === "CLOSED") return `${base} · ${t("right_panel.git.pr_closed")}`;
                  if (activePr().isDraft) return `${base} · ${t("right_panel.git.pr_draft")}`;
                  return base;
                };
                return (
                  <Button
                    testID="title-pr-badge"
                    accessibilityLabel={t("right_panel.git.open_pr", { number: activePr().number })}
                    class={`shrink-0 flex-row items-center gap-1 rounded-full border px-2 py-0.5 hover:opacity-90 ${prTone()}`}
                    onPress={() => openUrl(activePr().url)}
                  >
                    <Icon size={11} color={prColor()} name="git-pull-request" />
                    <Text class="text-[11px] font-medium">{prLabel()}</Text>
                  </Button>
                );
              }}
            </If>
          </View>
        </If>
      </View>
      <SkinTitleBarWidgets {...props} />
      <If when={!inSettings()}>
        <View class="shrink-0 flex-row items-center gap-0.5">
          <Button
            testID="terminal-toggle"
            selected={props.terminalVisible}
            accessibilityLabel={t(props.terminalVisible ? "title_bar.close_terminal" : "title_bar.open_terminal")}
            class="h-7 w-7 items-center justify-center rounded-(--radius) hover:bg-muted selected:bg-accent active:bg-accent"
            onPress={props.onToggleTerminal}
          >
            <Icon size={13} color={token("secondary-foreground")} name="square-terminal" />
          </Button>
          <If when={!props.rightPanelShown}>
            <Button
              testID="right-panel-toggle"
              accessibilityLabel={t("title_bar.open_right_panel")}
              class="h-7 w-7 items-center justify-center rounded-(--radius) hover:bg-muted active:bg-accent"
              onPress={props.onToggleRight}
            >
              <Icon size={13} color={token("secondary-foreground")} name="panel-right-open" />
            </Button>
          </If>
        </View>
      </If>
      <If when={createBranchOpen()}>
        <Dialog
          open
          testID="title-branch-create-dialog"
          animation={reduceMotion() ? "none" : "fade"}
          accessibilityLabel={t("right_panel.git.create_branch_title")}
          backdropClass="bg-black/50"
          backdropStyle={DIALOG_BACKDROP_BLUR_STYLE}
          onOpenChange={({ open }) => { if (!open) createBranchOpen.set(false); }}
          class="m-auto w-[420px] max-w-[92%] gap-4 rounded-xl border border-border bg-popover/95 p-5 shadow-xl"
          style={FLOATING_GLASS_STYLE}
        >
          <View class="gap-1">
            <Text class="text-base font-semibold text-foreground">{t("right_panel.git.create_branch_title")}</Text>
          </View>
          <View class="gap-3">
            <View class="gap-1">
              <Text class="text-xs text-muted-foreground">{t("right_panel.git.create_branch_name")}</Text>
              <Input
                testID="title-branch-create-input"
                value={newBranchName()}
                placeholder={t("right_panel.git.create_branch_placeholder")}
                onChange={({ value }) => newBranchName.set(value)}
                onSubmit={() => void submitCreateBranch()}
                class="h-9 rounded-(--radius) border border-border bg-background px-3 py-2 font-mono text-xs text-foreground placeholder:text-muted-foreground"
              />
            </View>
            <View class="gap-1">
              <Text class="text-xs text-muted-foreground">{t("right_panel.git.create_branch_base")}</Text>
              <Select
                items={[
                  { value: "__head__", title: t("right_panel.git.create_branch_current", { branch: activeBranch() ?? "HEAD" }) },
                  ...store.gitBranches().map((branch) => ({ value: branch, title: branch })),
                ]}
                value={newBranchBase()}
                onChange={({ value }) => { if (value !== null) newBranchBase.set(value); }}
                accessibilityLabel={t("right_panel.git.create_branch_base")}
                placement="bottom"
                align="start"
                popupClass="w-80 rounded-xl border border-border bg-popover p-1 shadow-xl"
                itemClass="rounded-(--radius) px-3 py-1.5 hover:bg-accent selected:bg-accent/60"
                renderItem={(item) => <Text style={{ numberOfLines: 1 }} class="font-mono text-xs text-foreground">{item.title}</Text>}
                trigger={
                  <View role="button" testID="title-branch-create-base" class="h-9 w-full cursor-pointer flex-row items-center rounded-(--radius) border border-border bg-background px-3 hover:bg-accent">
                    <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 font-mono text-xs text-foreground">
                      {newBranchBase() === "__head__"
                        ? t("right_panel.git.create_branch_current", { branch: activeBranch() ?? "HEAD" })
                        : newBranchBase()}
                    </Text>
                    <Icon name="chevron-down" size={12} />
                  </View>
                }
              />
            </View>
            <If when={store.gitActionError().length > 0}>
              <Text class="text-xs text-destructive">{store.gitActionError()}</Text>
            </If>
          </View>
          <View class="flex-row items-center justify-end gap-2 border-t border-border pt-3">
            <Button
              testID="title-branch-create-cancel"
              class="rounded-(--radius) border border-border px-3.5 py-1.5 hover:bg-accent"
              onPress={() => createBranchOpen.set(false)}
            >
              <Text class="text-xs text-foreground">{t("common.cancel")}</Text>
            </Button>
            <Button
              testID="title-branch-create-submit"
              disabled={!newBranchName().trim() || store.gitActionBusy()}
              class="rounded-(--radius) bg-primary px-3.5 py-1.5 hover:opacity-90 disabled:opacity-40"
              onPress={() => void submitCreateBranch()}
            >
              <Text class="text-xs font-medium text-primary-foreground">{t("right_panel.git.create_branch_submit")}</Text>
            </Button>
          </View>
        </Dialog>
      </If>
      <SkinSurfaceDecorators ui={props} target="title-bar" layer="above" />
    </View>
  );
}
