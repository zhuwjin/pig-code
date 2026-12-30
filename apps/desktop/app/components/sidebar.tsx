import { Animated, Canvas, Clipboard, type CompositeAnimation, computed, Easing, List, reduceMotion, Scroll, Text, View, createAnimatedValue, effect, linkedSignal, platform, signal, token } from "nsh";
import { Button, Collapsible, ContextMenu, Input, Menu, MenuItem, MenuSeparator, Tooltip } from "nsh/base";
import { titleBar } from "nsh/desktop";
import { revealLocalPath } from "../desktop-paths";
import { desktopUpdater, type DesktopUpdaterController } from "../desktop-updater";
import { POPUP_MOTION_CLASS, SIDEBAR_MACOS, popupGlassProps } from "../ui/glass";
import { appLocale, t } from "../i18n";
import { resolveLocalizedLabel } from "../../../../sdk/pig-ui-plugin/index";
import type { SessionMeta } from "../protocol";
import type { UiContext } from "../ui-context";
import { sessionWorkspacePath, workspaceIdentityKey, workspaceName, workspaceOptions } from "../ui-context";
import { SidebarBrand } from "./brand";
import { BotAvatar, GroupAvatarStack } from "./bot-avatar";
import { BotQuickCreateDialog } from "./bot-quick-create";
import { DirectoryPicker } from "./directory-picker";
import { ExtensionBoundary } from "./extension-boundary";
import { Icon } from "./icon";
import { SkinSurfaceDecorators, activeSkinOf, hasCustomBackground } from "./skin-surface";
import { SETTINGS_GROUPS, type SettingsPageId } from "./settings/settings-page";
import {
  formatSettingsBreadcrumb,
  searchSettingsEntries,
  type SettingsSearchTarget,
} from "./settings/settings-search";
import { taskRefLabel, taskStatusClass, taskStatusLabelKey } from "./task-dialog";
import { TeamCreateDialog } from "./team-workspace";
import { TITLE_BAR_HEIGHT } from "./window-controls";

const WORKSPACE_PAGE_SIZE = 5;
const workspaceExpanded = signal(true);
const workspaceCollapsedMap = signal<Record<string, boolean>>({});
const workspaceShownByKey = signal<Record<string, number>>({});
const workspacePageOpenByKey = signal<Record<string, boolean>>({});
const sidebarView = signal<"workspace" | "flat">("workspace");

type SidebarWorkspaceGroup = {
  key: string;
  path: string;
  remoteDeviceId: string | null;
  alias: string | null;
  isCurrent: boolean;
};

function sidebarWorkspaceKey(path: string, remoteDeviceId: string | null): string {
  return workspaceIdentityKey(path, remoteDeviceId);
}

export function formatSessionTime(updatedAt: number, nowSeconds = Math.floor(Date.now() / 1000)): string {
  const diff = Math.max(0, Math.floor(nowSeconds - updatedAt));
  if (diff < 60) return t("sidebar.time.just_now");
  if (diff < 3600) return t("sidebar.time.minutes", { count: Math.floor(diff / 60) });
  if (diff < 86400) return t("sidebar.time.hours", { count: Math.floor(diff / 3600) });
  const days = Math.floor(diff / 86400);
  if (days < 7) return t("sidebar.time.days", { count: days });
  if (days < 30) return t("sidebar.time.weeks", { count: Math.floor(days / 7) });
  return t("sidebar.time.months", { count: Math.floor(days / 30) });
}

export function workspaceSessionLimit(shown: number, open: boolean): number {
  return open ? shown : WORKSPACE_PAGE_SIZE;
}

export function nextWorkspaceSessionLimit(shown: number, open: boolean): number {
  return workspaceSessionLimit(shown, open) + WORKSPACE_PAGE_SIZE;
}

export function sessionTitleScroll(titleWidth: number, viewportWidth: number): { offset: number; duration: number } {
  const distance = Math.max(0, titleWidth - viewportWidth + 2);
  return { offset: -distance, duration: distance / 94 * 1000 };
}

function formatBadgeCount(count: number): string {
  return count > 9 ? "9+" : String(count);
}

function AnimatedChevron(props: { open: () => boolean; color: string; class?: string; size?: number }) {
  const progress = createAnimatedValue(props.open() ? 1 : 0);
  const rotate = progress.interpolate({ inputRange: [0, 1], outputRange: ["0deg", "90deg"] });
  let prev = props.open();
  let anim: CompositeAnimation | undefined;
  effect(() => {
    const next = props.open();
    if (next === prev) return;
    prev = next;
    anim?.stop();
    if (reduceMotion()) {
      progress.set(next ? 1 : 0);
      return;
    }
    anim = Animated.spring(progress, { toValue: next ? 1 : 0, stiffness: 320, damping: 28, mass: 0.9 });
    anim.start();
  });
  effect(() => () => anim?.stop());
  return (
    <View style={{ rotate }} class="shrink-0 items-center justify-center">
      <Icon
        name="chevron-right"
        size={props.size ?? 12}
        color={props.color}
        class={props.class ?? "shrink-0"}
      />
    </View>
  );
}

function SessionTiming(props: { store: UiContext["store"]; session: () => SessionMeta }) {
  const running = () => props.store.running()[props.session().id] ?? false;
  const pendingAttention = () => props.store.sessionPendingAttention(props.session().id) > 0;
  const unreadCount = () => props.store.sessionUnreadCount(props.session().id);
  const selected = () => (props.store.loadingSessionId() ?? props.store.current()) === props.session().id;
  return (
    <>
      <If when={pendingAttention()}>
        <View
          testID={`session-attention-${props.session().id}`}
          class="h-2 w-2 shrink-0 rounded-full"
          style={{ backgroundColor: token("warning") }}
        />
      </If>
      <If when={!pendingAttention() && unreadCount() > 0 && !selected()}>
        <View
          testID={`session-unread-${props.session().id}`}
          class="h-4 min-w-4 shrink-0 items-center justify-center rounded-full bg-primary px-1"
        >
          <Text
            class="text-[10px] font-medium text-primary-foreground"
            style={{ fontVariant: ["tabular-nums"] }}
          >
            {formatBadgeCount(unreadCount())}
          </Text>
        </View>
      </If>
      <If when={running()}>
        <Icon name="loader-circle" size={12} class="shrink-0 animate-spin opacity-75" color={token("sidebar-foreground")} />
      </If>
      <If when={!running()}>
        <Text
          testID={`session-time-${props.session().id}`}
          class="shrink-0 text-xs text-sidebar-foreground/65"
        >
          {formatSessionTime(props.session().updated_at)}
        </Text>
      </If>
    </>
  );
}

export function blendColors(background: string, foreground: string, amount: number): string {
  const channels = (color: string): number[] | null => {
    if (!/^#[0-9a-f]{6}(?:[0-9a-f]{2})?$/i.test(color)) return null;
    return [1, 3, 5].map((index) => parseInt(color.slice(index, index + 2), 16));
  };
  const base = channels(background);
  const overlay = channels(foreground);
  if (!base || !overlay) return background;
  return `#${base.map((channel, index) =>
    Math.round(channel * (1 - amount) + overlay[index] * amount).toString(16).padStart(2, "0")
  ).join("")}`;
}

function SessionTitle(props: { session: () => SessionMeta; selected: () => boolean; rowHovered?: () => boolean; fontFamily?: string | null }) {
  const offset = createAnimatedValue(0);
  const hovering = signal(false);
  const text = () => props.session().title || t("sidebar.untitled_session");
  const titleKey = computed(() => `${props.session().id}:${props.session().title}`);
  const titleWidth = linkedSignal(() => {
    void titleKey();
    return 0;
  });
  let viewportWidth = 0;
  const fade = linkedSignal(() => {
    void titleKey();
    void hovering();
    return sessionTitleScroll(titleWidth(), viewportWidth).offset < -1;
  });
  let started = false;
  let run = 0;
  let scheduled: number | undefined;
  const start = () => {
    const scroll = sessionTitleScroll(titleWidth(), viewportWidth);
    fade.set(scroll.offset < -1);
    if (started || !hovering()) return;
    if (scroll.offset >= -1) {
      fade.set(false);
      return;
    }
    started = true;
    fade.set(true);
    const currentRun = run;
    void offset.timing(scroll.offset, {
      duration: scroll.duration,
      easing: Easing.linear,
      delay: 480,
    }).then((finished) => {
      if (finished && run === currentRun) fade.set(false);
    });
  };
  effect(() => {
    void props.session().id;
    void props.session().title;
    const active = hovering();
    started = false;
    run += 1;
    offset.stop();
    offset.set(0);
    if (active) scheduled = requestAnimationFrame(start);
    return () => {
      run += 1;
      if (scheduled !== undefined) cancelAnimationFrame(scheduled);
      scheduled = undefined;
      offset.stop();
    };
  });
  return (
    <View
      testID={fade() ? "session-title-fade" : undefined}
      class="relative min-w-0 flex-1 overflow-hidden"
      style={fade() ? { maskImage: "linear-gradient(to right, black 78%, transparent)" } : undefined}
      onLayout={({ bounds }) => {
        viewportWidth = bounds.size.width;
        start();
      }}
      onMouseEnter={() => hovering.set(true)}
      onMouseLeave={() => hovering.set(false)}
    >
      <Canvas
        class="absolute h-px w-px opacity-0"
        style={{ pointerEvents: "none", width: 1, height: 1 }}
        draw={(cx) => {
          cx.font = `14px ${props.fontFamily ? JSON.stringify(props.fontFamily) : "system-ui"}`;
          titleWidth.set(cx.measureText(text()).width);
          start();
        }}
      />
      <Text
        testID="session-title-text"
        class="shrink-0 whitespace-nowrap text-left text-sm text-sidebar-foreground"
        style={{ numberOfLines: 1, textOverflow: "clip", width: titleWidth() > 0 ? titleWidth() : undefined, transform: [{ translateX: offset }] }}
      >
        {text()}
      </Text>
    </View>
  );
}

export function Sidebar(props: UiContext & {
  mode: "workspace" | "settings";
  settingsPage: SettingsPageId;
  onNavigateSettings: (page: SettingsPageId) => void;
  onNavigateSettingsTarget?: (target: SettingsSearchTarget) => void;
  onBackSettings: () => void;
  onToggle: () => void;
  onOpenSettings: () => void;
  onOpenUpdateSettings?: () => void;
  onOpenSearch: () => void;
  updater?: DesktopUpdaterController;
}) {
  const { store, themeStore } = props;
  const updater = props.updater ?? desktopUpdater;
  const settingsQuery = signal("");
  const manageOpen = signal(false);
  const deviceMenuOpen = signal(false);
  const openWorkspaceMenuKey = signal<string | null>(null);
  const quickCreateOpen = signal(false);
  const teamCreateOpen = signal(false);
  const addWorkspaceOpen = signal(false);
  const botExpandedMap = signal<Record<string, boolean>>({});
  const channelExpandedMap = signal<Record<string, boolean>>({});
  const workspacesSectionExpanded = signal(true);
  const botsSectionExpanded = signal(true);
  const hoveredSession = signal<string | null>(null);
  const renaming = signal<
    | { kind: "workspace"; id: string; remoteDeviceId: string | null; key: string }
    | { kind: "session"; id: string }
    | null
  >(null);
  const renameValue = signal("");
  const isOverlayWorkspaceOpen = () =>
    store.tasksWorkspaceOpen() || store.routinesWorkspaceOpen() || store.needsYouOpen();
  const activeBotId = () =>
    store.workMode() === "bot" && !isOverlayWorkspaceOpen()
      ? (store.activeBot()?.bot_id ?? store.heroBotId() ?? null)
      : null;

  const workspaceGroups = (): SidebarWorkspaceGroup[] => workspaceOptions(store).map((workspace) => ({
    key: workspace.key,
    path: workspace.path,
    remoteDeviceId: workspace.remoteDeviceId,
    alias: workspace.alias,
    isCurrent: workspace.current,
  }));

  const startWorkspaceRename = (group: SidebarWorkspaceGroup, value: string) => {
    renaming.set({ kind: "workspace", id: group.path, remoteDeviceId: group.remoteDeviceId, key: group.key });
    renameValue.set(value);
  };
  const startSessionRename = (id: string, value: string) => {
    renaming.set({ kind: "session", id });
    renameValue.set(value);
  };
  const commitRename = () => {
    const target = renaming();
    if (!target) return;
    const value = renameValue().trim();
    renaming.set(null);
    if (target.kind === "workspace") {
      store.renameWorkspace(target.id, !value || value === workspaceName(target.id) ? null : value, target.remoteDeviceId);
    } else if (value) {
      store.renameSession(target.id, value);
    }
  };
  const pinnedSessions = () => store.sessions()
    .filter((session) => !session.bot_id && !session.channel_id && session.pinned)
    .sort((a, b) => b.updated_at - a.updated_at);
  const globalSessions = () => store.sessions()
    .filter((session) => !session.bot_id && !session.channel_id && session.global && !session.pinned)
    .sort((a, b) => b.updated_at - a.updated_at);
  const sessionsForGroup = (group: SidebarWorkspaceGroup) => store.sessions()
    .filter((session) =>
      !session.bot_id
      && !session.channel_id
      && !session.global
      && !session.pinned
      && sidebarWorkspaceKey(sessionWorkspacePath(session), session.remote_device_id ?? null) === group.key
    )
    .sort((a, b) => b.updated_at - a.updated_at);
  const flatSessions = () => store.sessions()
    .filter((session) => !session.bot_id && !session.channel_id)
    .sort((a, b) => Number(b.pinned) - Number(a.pinned) || b.updated_at - a.updated_at);
  const isGroupExpanded = (key: string) => {
    const override = workspaceCollapsedMap()[key];
    return override === undefined ? workspaceExpanded() : !override;
  };
  const toggleGroupExpanded = (key: string) => {
    const next = !isGroupExpanded(key);
    if (workspaceGroups().length <= 1) {
      workspaceExpanded.set(next);
      workspaceCollapsedMap.set({});
    } else {
      workspaceCollapsedMap.update((map) => ({ ...map, [key]: !next }));
    }
  };
  const groupShown = (key: string) => workspaceShownByKey()[key] ?? WORKSPACE_PAGE_SIZE;
  const groupPageOpen = (key: string) => workspacePageOpenByKey()[key] ?? false;
  const showMoreForGroup = (key: string) => {
    const next = nextWorkspaceSessionLimit(groupShown(key), groupPageOpen(key));
    workspaceShownByKey.update((map) => ({ ...map, [key]: next }));
    workspacePageOpenByKey.update((map) => ({ ...map, [key]: true }));
  };
  const collapseSessionsForGroup = (key: string) => {
    workspacePageOpenByKey.update((map) => ({ ...map, [key]: false }));
    workspaceShownByKey.update((map) => ({ ...map, [key]: WORKSPACE_PAGE_SIZE }));
  };
  const workspaceItems = (group: () => SidebarWorkspaceGroup) => (
    <>
      <MenuItem testID="workspace-new-task" class="flex-row items-center gap-2 rounded-(--radius) px-2 py-0.5 hover:bg-accent" onSelect={() => store.newTaskInWorkspace(group().path, group().remoteDeviceId)}>
        <Icon testID="workspace-new-task-icon" name="plus" size={13} color={token("muted-foreground")} />
        <Text class="flex-1 text-sm text-foreground">{t("sidebar.new_task")}</Text>
      </MenuItem>
      <MenuItem testID="workspace-tasks" class="flex-row items-center gap-2 rounded-(--radius) px-2 py-0.5 hover:bg-accent" onSelect={() => void store.openTasksWorkspace("all", null, group().path)}>
        <Icon testID="workspace-tasks-icon" name="list-checks" size={13} color={token("muted-foreground")} />
        <Text class="flex-1 text-sm text-foreground">{t("sidebar.tasks")}</Text>
      </MenuItem>
      <MenuItem testID="workspace-routines" class="flex-row items-center gap-2 rounded-(--radius) px-2 py-0.5 hover:bg-accent" onSelect={() => store.openProjectRoutines(group().path)}>
        <Icon testID="workspace-routines-icon" name="clock" size={13} color={token("muted-foreground")} />
        <Text class="flex-1 text-sm text-foreground">{t("sidebar.routines")}</Text>
      </MenuItem>
      <MenuItem testID="workspace-view-files" class="flex-row items-center gap-2 rounded-(--radius) px-2 py-0.5 hover:bg-accent" onSelect={() => store.openWorkspaceFiles(group().path, group().remoteDeviceId)}>
        <Icon testID="workspace-view-files-icon" name="folder-search" size={13} color={token("muted-foreground")} />
        <Text class="flex-1 text-sm text-foreground">{t("sidebar.view_files")}</Text>
      </MenuItem>
      <MenuSeparator class="my-0.5 h-px bg-border" />
      <MenuItem testID="workspace-copy-path" class="flex-row items-center gap-2 rounded-(--radius) px-2 py-0.5 hover:bg-accent" onSelect={() => void Clipboard.writeText(group().path)}>
        <Icon testID="workspace-copy-path-icon" name="copy" size={13} color={token("muted-foreground")} />
        <Text class="flex-1 text-sm text-foreground">{t("sidebar.copy_path")}</Text>
      </MenuItem>
      <If when={!group().remoteDeviceId}>
        <MenuItem testID="workspace-reveal-path" class="flex-row items-center gap-2 rounded-(--radius) px-2 py-0.5 hover:bg-accent" onSelect={() => void revealLocalPath(group().path)}>
          <Icon testID="workspace-reveal-path-icon" name="folder-open" size={13} color={token("muted-foreground")} />
          <Text class="flex-1 text-sm text-foreground">{t("sidebar.reveal_in_file_manager")}</Text>
        </MenuItem>
      </If>
      <MenuItem
        testID="workspace-rename"
        class="flex-row items-center gap-2 rounded-(--radius) px-2 py-0.5 hover:bg-accent"
        onSelect={() => startWorkspaceRename(group(), group().alias || workspaceName(group().path))}
      >
        <Icon testID="workspace-rename-icon" name="pencil" size={13} color={token("muted-foreground")} />
        <Text class="flex-1 text-sm text-foreground">{t("sidebar.rename")}</Text>
      </MenuItem>
      <MenuSeparator class="my-0.5 h-px bg-border" />
      <MenuItem testID="workspace-remove" class="flex-row items-center gap-2 rounded-(--radius) px-2 py-0.5 hover:bg-accent" onSelect={() => store.removeWorkspace(group().path, group().remoteDeviceId)}>
        <Icon testID="workspace-remove-icon" name="folder-minus" size={13} color={token("muted-foreground")} />
        <Text class="flex-1 text-sm text-foreground">{t("sidebar.remove_workspace")}</Text>
      </MenuItem>
    </>
  );
  const sessionItems = (session: () => SessionMeta) => (
    <>
      <MenuItem
        testID={`session-rename-${session().id}`}
        class="flex-row items-center gap-2 rounded-(--radius) px-2 py-0.5 hover:bg-accent"
        onSelect={() => startSessionRename(session().id, session().title)}
      >
        <Icon testID="session-rename-icon" name="pencil" size={13} color={token("muted-foreground")} />
        <Text class="flex-1 text-sm text-foreground">{t("sidebar.rename")}</Text>
      </MenuItem>
      <MenuItem
        testID={`session-regenerate-title-${session().id}`}
        class="flex-row items-center gap-2 rounded-(--radius) px-2 py-0.5 hover:bg-accent"
        onSelect={() => store.regenerateSessionTitle(session().id)}
      >
        <Icon testID="session-regenerate-title-icon" name="sparkles" size={13} color={token("muted-foreground")} />
        <Text class="flex-1 text-sm text-foreground">{t("sidebar.regenerate_title")}</Text>
      </MenuItem>
      <MenuItem
        testID={`session-pin-${session().id}`}
        class="flex-row items-center gap-2 rounded-(--radius) px-2 py-0.5 hover:bg-accent"
        onSelect={() => store.setSessionPinned(session().id, !session().pinned)}
      >
        <Icon testID="session-pin-icon" name={session().pinned ? "star-off" : "star"} size={13} color={token("muted-foreground")} />
        <Text class="flex-1 text-sm text-foreground">{t(session().pinned ? "sidebar.unpin" : "sidebar.pin")}</Text>
      </MenuItem>
      <MenuItem
        testID={`session-archive-${session().id}`}
        class="flex-row items-center gap-2 rounded-(--radius) px-2 py-0.5 hover:bg-accent"
        onSelect={() => store.setSessionArchived(session().id, !session().archived)}
      >
        <Icon testID="session-archive-icon" name={session().archived ? "undo-2" : "inbox"} size={13} color={token("muted-foreground")} />
        <Text class="flex-1 text-sm text-foreground">{t(session().archived ? "sidebar.unarchive" : "sidebar.archive")}</Text>
      </MenuItem>
      <MenuSeparator class="my-0.5 h-px bg-border" />
      <MenuItem
        testID={`session-delete-${session().id}`}
        class="flex-row items-center gap-2 rounded-(--radius) px-2 py-0.5 hover:bg-accent"
        onSelect={() => store.deleteSession(session().id)}
      >
        <Icon testID="session-delete-icon" name="trash" size={13} color={token("muted-foreground")} />
        <Text class="flex-1 text-sm text-foreground">{t("sidebar.delete_session")}</Text>
      </MenuItem>
    </>
  );
  const renderWorkspaceRow = (group: () => SidebarWorkspaceGroup, index: () => number) => {
    const isRenamingThis = () => {
      const current = renaming();
      return current?.kind === "workspace" && current.key === group().key;
    };
    const menuOpen = () => openWorkspaceMenuKey() === group().key;
    const expanded = () => isGroupExpanded(group().key);
    const remoteDevice = () => store.remoteDeviceById(group().remoteDeviceId);
    const displayName = () => group().alias || workspaceName(group().path);
    const suffix = () => (group().isCurrent ? "" : `-${index()}`);
    const workspacePending = () => store.workspacePendingAttention(group().path, group().remoteDeviceId) > 0;
    const workspaceUnread = () => store.workspaceUnreadCount(group().path, group().remoteDeviceId);
    return (
      <>
        <If when={isRenamingThis()}>
          <View class="mb-0 flex-row items-center rounded-(--radius) px-2 py-1.5">
            <Input
              testID="workspace-rename-input"
              autoFocus
              value={renameValue()}
              onChange={({ value }) => renameValue.set(value)}
              onSubmit={commitRename}
              onBlur={commitRename}
              class="min-w-0 flex-1 rounded-(--radius) border border-border bg-background px-2 py-1.5 text-sm text-foreground"
            />
          </View>
        </If>
        <If when={!isRenamingThis()}>
          <ContextMenu
            {...popupGlassProps("menu")}
            popupClass={`w-44 rounded-xl border border-border bg-popover/85 p-1 shadow-xl ${POPUP_MOTION_CLASS}`}
            trigger={
              <View class="group relative mb-0">
                <Button
                  testID={`workspace-row${suffix()}`}
                  accessibilityLabel={t(expanded() ? "sidebar.collapse_current_workspace" : "sidebar.expand_current_workspace")}
                  class={`w-full flex-row items-center gap-2 rounded-(--radius) px-2 py-1.5 ${menuOpen() ? "bg-sidebar-accent pr-14" : "hover:bg-sidebar-accent group-hover:bg-sidebar-accent group-hover:pr-14"}`}
                  onPress={() => toggleGroupExpanded(group().key)}
                >
                  <Icon
                    name={remoteDevice() ? "server" : (expanded() ? "folder-open" : "folder-closed")}
                    color={remoteDevice() ? token("sidebar-primary") : token("sidebar-foreground")}
                    class={remoteDevice() ? undefined : "opacity-75"}
                  />
                  <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-left text-sm text-sidebar-foreground">
                    {displayName()}
                  </Text>
                  <If when={!expanded() && workspacePending()}>
                    <View
                      testID={`workspace-attention${suffix()}`}
                      class="h-2 w-2 shrink-0 rounded-full group-hover:hidden"
                      style={{ backgroundColor: token("warning") }}
                    />
                  </If>
                  <If when={!expanded() && !workspacePending() && workspaceUnread() > 0}>
                    <View
                      testID={`workspace-unread${suffix()}`}
                      class="h-4 min-w-4 shrink-0 items-center justify-center rounded-full bg-primary px-1 group-hover:hidden"
                    >
                      <Text
                        class="text-[10px] font-medium text-primary-foreground"
                        style={{ fontVariant: ["tabular-nums"] }}
                      >
                        {formatBadgeCount(workspaceUnread())}
                      </Text>
                    </View>
                  </If>
                  <If when={remoteDevice() !== null}>
                    <Text
                      testID={`sidebar-workspace-remote-badge${suffix()}`}
                      style={{ numberOfLines: 1 }}
                      class="max-w-20 shrink-0 rounded bg-primary/15 px-1.5 py-0.5 text-[10px] text-primary group-hover:hidden"
                    >
                      {remoteDevice()!.name}
                    </Text>
                  </If>
                </Button>
                <View class={`absolute right-1 top-0 bottom-0 items-center gap-1 ${menuOpen() ? "flex" : "hidden group-hover:flex"}`}>
                  <Menu
                    open={menuOpen()}
                    onOpenChange={({ open: value }) => openWorkspaceMenuKey.set(value ? group().key : null)}
                    placement="bottom"
                    align="end"
                    {...popupGlassProps("menu")}
                    popupClass={`w-44 rounded-xl border border-border bg-popover/85 p-1 shadow-xl ${POPUP_MOTION_CLASS}`}
                    trigger={
                      <View role="button" testID={`workspace-menu${suffix()}`} accessibilityLabel={t("sidebar.workspace_menu")} class="h-6 w-6 flex-row items-center justify-center rounded-(--radius) hover:bg-sidebar-accent">
                        <Icon name="ellipsis" size={14} color={token("sidebar-foreground")} class="opacity-75" />
                      </View>
                    }
                  >
                    {workspaceItems(group)}
                  </Menu>
                  <Button
                    testID={`workspace-add${suffix()}`}
                    accessibilityLabel={t("sidebar.new_task")}
                    class="h-6 w-6 flex-row items-center justify-center rounded-(--radius) hover:bg-sidebar-accent"
                    onPress={() => store.newTaskInWorkspace(group().path, group().remoteDeviceId)}
                  >
                    <Icon name="plus" size={14} color={token("sidebar-foreground")} class="opacity-75" />
                  </Button>
                </View>
              </View>
            }
          >
            {workspaceItems(group)}
          </ContextMenu>
        </If>
      </>
    );
  };
  const renderSessionRow = (session: () => SessionMeta, detailed: () => boolean) => (
    <>
      <If when={renaming()?.kind === "session" && renaming()?.id === session().id}>
        <View class={`flex-row items-center py-1.5 ${detailed() ? "px-2" : "pl-8 pr-2"}`}>
          <Input
            testID="session-rename-input"
            autoFocus
            value={renameValue()}
            onChange={({ value }) => renameValue.set(value)}
            onSubmit={commitRename}
            onBlur={commitRename}
            class="min-w-0 flex-1 rounded-(--radius) border border-border bg-background px-2 py-1.5 text-sm text-foreground"
          />
        </View>
      </If>
      <If when={renaming()?.kind !== "session" || renaming()?.id !== session().id}>
        <ContextMenu
          {...popupGlassProps("menu")}
          popupClass={`w-44 rounded-xl border border-border bg-popover/85 p-1 shadow-xl ${POPUP_MOTION_CLASS}`}
          trigger={
            <View
              class="group relative"
              onMouseEnter={() => hoveredSession.set(session().id)}
              onMouseLeave={() => hoveredSession.update((current) => current === session().id ? null : current)}
            >
              <Button
                testID={`session-${session().id}`}
                selected={!isOverlayWorkspaceOpen() && store.workMode() === "project" && (store.loadingSessionId() ?? store.current()) === session().id}
                class={themeStore.classes(
                  "sidebar.session",
                  `w-full flex-row items-center rounded-(--radius) py-1.5 hover:bg-sidebar-accent group-hover:bg-sidebar-accent group-hover:pr-14 selected:bg-sidebar-accent ${detailed() ? "px-2" : "pl-8 pr-2"}`,
                )}
                onPress={() => store.openSession(session().id)}
              >
                <If when={!detailed()}>
                  <View class="min-w-0 flex-1 gap-0.5">
                    <View class="min-w-0 flex-row items-center gap-1.5">
                      <If when={store.taskBySessionId(session().id)}>
                        {(linkedTask) => (
                          <Text
                            testID={`session-task-badge-${session().id}`}
                            class="shrink-0 rounded bg-primary/15 px-1 py-0.5 font-mono text-[10px] font-semibold text-primary"
                          >
                            {taskRefLabel(linkedTask())}
                          </Text>
                        )}
                      </If>
                      <SessionTitle session={session} selected={() => !isOverlayWorkspaceOpen() && store.workMode() === "project" && (store.loadingSessionId() ?? store.current()) === session().id} rowHovered={() => hoveredSession() === session().id} fontFamily={themeStore.fonts().ui} />
                      <View class="flex-row items-center gap-1.5 group-hover:hidden">
                        <SessionTiming store={store} session={session} />
                      </View>
                    </View>
                    <If when={Boolean(session().worktree_branch)}>
                      <View class="min-w-0 flex-row items-center gap-1">
                        <Icon
                          testID={`session-worktree-icon-${session().id}`}
                          name="git-branch"
                          size={10}
                          color={token("primary")}
                        />
                        <Text
                          testID={`session-worktree-branch-${session().id}`}
                          style={{ numberOfLines: 1 }}
                          class="min-w-0 flex-1 text-left font-mono text-[11px] text-sidebar-foreground/65"
                        >
                          {session().worktree_branch}
                        </Text>
                      </View>
                    </If>
                  </View>
                </If>
                <If when={detailed()}>
                  <View testID="session-detail" class="min-w-0 flex-1 gap-0.5">
                    <View class="flex-row items-center gap-2">
                      <SessionTitle session={session} selected={() => (store.loadingSessionId() ?? store.current()) === session().id} rowHovered={() => hoveredSession() === session().id} fontFamily={themeStore.fonts().ui} />
                      <View class="flex-row items-center gap-2 group-hover:hidden">
                        <SessionTiming store={store} session={session} />
                      </View>
                    </View>
                    <View class="flex-row items-center gap-1">
                      <Icon
                        name={session().global ? "globe" : session().remote_device_id ? "server" : session().worktree_branch ? "git-branch" : "folder-closed"}
                        size={12}
                        color={(session().remote_device_id || session().worktree_branch) && !session().global ? token("sidebar-primary") : token("sidebar-foreground")}
                        class={(session().remote_device_id || session().worktree_branch) && !session().global ? undefined : "opacity-65"}
                      />
                      <Text
                        testID={`session-workspace-${session().id}`}
                        style={{ numberOfLines: 1 }}
                        class="min-w-0 flex-1 text-left text-xs text-sidebar-foreground/65"
                      >
                        {session().global
                          ? (store.botById(session().bot_id)?.name ?? t("sidebar.global_session"))
                          : (session().remote_device_id && store.remoteDeviceById(session().remote_device_id)
                            ? `${store.remoteDeviceById(session().remote_device_id)!.name} · ${workspaceName(sessionWorkspacePath(session()))}`
                            : session().worktree_branch
                              ? `${workspaceName(sessionWorkspacePath(session()))} · ${session().worktree_branch}`
                              : workspaceName(sessionWorkspacePath(session())))}
                      </Text>
                    </View>
                  </View>
                </If>
              </Button>
              <View class="absolute right-1 top-0 bottom-0 hidden items-center gap-1 group-hover:flex">
                <Button
                  testID={`pin-${session().id}`}
                  accessibilityLabel={t(session().pinned ? "sidebar.unpin" : "sidebar.pin")}
                  class="h-6 w-6 flex-row items-center justify-center rounded-(--radius) hover:bg-sidebar-accent"
                  onPress={() => store.setSessionPinned(session().id, !session().pinned)}
                >
                  <Icon name={session().pinned ? "star-fill" : "star"} size={14} color={token("sidebar-foreground")} class="opacity-75" />
                </Button>
                <Button
                  testID={`archive-${session().id}`}
                  accessibilityLabel={t(session().archived ? "sidebar.unarchive" : "sidebar.archive")}
                  class="h-6 w-6 flex-row items-center justify-center rounded-(--radius) hover:bg-sidebar-accent"
                  onPress={() => store.setSessionArchived(session().id, !session().archived)}
                >
                  <Icon name={session().archived ? "undo-2" : "inbox"} size={14} color={token("sidebar-foreground")} class="opacity-75" />
                </Button>
              </View>
            </View>
          }
        >
          {sessionItems(session)}
        </ContextMenu>
      </If>
    </>
  );
  const nativeSidebarGlass = () =>
    themeStore.windowGlass() &&
    !hasCustomBackground(props) &&
    (platform.os === "windows" || platform.os === "macos");

  return (
    <View
      macos={nativeSidebarGlass() ? SIDEBAR_MACOS : undefined}
      style={themeStore.styles("sidebar.root")}
      class={themeStore.classes(
        "sidebar.root",
        `relative h-full w-full shrink-0 ${nativeSidebarGlass() ? "bg-sidebar/42" : "bg-sidebar"}`,
      )}
    >
      <SkinSurfaceDecorators ui={props} target="sidebar" layer="behind" />
      <If when={!nativeSidebarGlass() && !activeSkinOf(props)}>
        <View class="absolute inset-0 bg-foreground/5 pointer-events-none" />
      </If>
      <View
        desktop={{ windowDrag: true }}
        style={{ height: titleBar().height || TITLE_BAR_HEIGHT }}
        class={`shrink-0 flex-row items-center pr-1.5 ${platform.os === "macos" ? "justify-end pl-[80px]" : "justify-between pl-2.5"}`}
      >
        <If when={platform.os !== "macos"}><SidebarBrand ui={props} /></If>
        <Button
          testID="sidebar-toggle"
          accessibilityLabel={t("sidebar.collapse")}
          class="h-7 w-7 items-center justify-center rounded-(--radius) hover:bg-sidebar-accent active:bg-accent"
          onPress={props.onToggle}
        >
          <Icon name="panel-left" size={13} color={token("sidebar-foreground")} class="opacity-75" />
        </Button>
      </View>
      <If when={props.mode === "workspace"}>
        <View class="gap-1 p-2">
          <Button
            testID="sidebar-nav-needs-you"
            selected={store.needsYouOpen()}
            style={themeStore.styles("sidebar.nav-item")}
            class={themeStore.classes(
              "sidebar.nav-item",
              `group rounded-(--radius) border px-2 py-1.5 hover:bg-sidebar-accent selected:bg-sidebar-accent active:bg-accent ${
                store.needsYouCount() > 0 && !store.needsYouOpen()
                  ? "border-warning/35 bg-warning/10"
                  : "border-transparent"
              }`,
            )}
            onPress={() => store.openNeedsYou()}
          >
            <View class="flex-row items-center gap-2">
              <Icon
                name="inbox"
                color={store.needsYouCount() > 0 || store.needsYouOpen() ? token("warning") : token("sidebar-foreground")}
                class={store.needsYouCount() > 0 || store.needsYouOpen() ? undefined : "opacity-80"}
              />
              <Text
                class={`flex-1 text-left text-sm ${
                  store.needsYouOpen() || store.needsYouCount() > 0
                    ? "font-medium text-sidebar-accent-foreground"
                    : "text-sidebar-foreground"
                }`}
              >
                {t("sidebar.needs_you")}
              </Text>
              <If when={store.needsYouCount() > 0}>
                <View
                  testID="sidebar-needs-you-badge"
                  class="rounded-full bg-warning px-1.5 py-0.5"
                >
                  <Text class="font-mono text-[10px] font-semibold text-background">
                    {String(store.needsYouCount())}
                  </Text>
                </View>
              </If>
            </View>
          </Button>
          <Button
            testID="open-search"
            accessibilityLabel={t("sidebar.search")}
            style={themeStore.styles("sidebar.nav-item")}
            class={themeStore.classes("sidebar.nav-item", "group rounded-(--radius) px-2 py-1.5 hover:bg-sidebar-accent active:bg-accent")}
            onPress={props.onOpenSearch}
          >
            <View class="flex-row items-center gap-2">
              <Icon name="search" color={token("sidebar-foreground")} class="opacity-80" />
              <Text class="text-sm text-sidebar-foreground">{t("sidebar.search")}</Text>
              <View class="flex-1" />
              <Text class="rounded border border-sidebar-border px-1 text-[10px] text-sidebar-foreground/65 opacity-0 group-hover:opacity-100">
                {platform.os === "macos" ? "⌘K" : "Ctrl+K"}
              </Text>
            </View>
          </Button>
          <Button
            testID="sidebar-nav-tasks"
            selected={store.tasksWorkspaceOpen()}
            style={themeStore.styles("sidebar.nav-item")}
            class={themeStore.classes("sidebar.nav-item", "group rounded-(--radius) px-2 py-1.5 hover:bg-sidebar-accent selected:bg-sidebar-accent active:bg-accent")}
            onPress={() => void store.openTasksWorkspace("all")}
          >
            <View class="flex-row items-center gap-2">
              <Icon
                name="list-checks"
                color={store.tasksWorkspaceOpen() ? token("sidebar-primary") : token("sidebar-foreground")}
                class={store.tasksWorkspaceOpen() ? undefined : "opacity-80"}
              />
              <Text
                class={`flex-1 text-left text-sm ${
                  store.tasksWorkspaceOpen() ? "font-medium text-sidebar-accent-foreground" : "text-sidebar-foreground"
                }`}
              >
                {t("sidebar.tasks")}
              </Text>
              <If when={store.openTaskCount() > 0}>
                <Text class="rounded-full bg-sidebar-accent px-1.5 py-0.5 font-mono text-[10px] text-sidebar-foreground/80">
                  {String(store.openTaskCount())}
                </Text>
              </If>
            </View>
          </Button>
          <Button
            testID="sidebar-nav-routines"
            selected={store.routinesWorkspaceOpen()}
            style={themeStore.styles("sidebar.nav-item")}
            class={themeStore.classes("sidebar.nav-item", "group rounded-(--radius) px-2 py-1.5 hover:bg-sidebar-accent selected:bg-sidebar-accent active:bg-accent")}
            onPress={() => void store.openRoutinesWorkspace()}
          >
            <View class="flex-row items-center gap-2">
              <Icon
                name="clock"
                color={store.routinesWorkspaceOpen() ? token("sidebar-primary") : token("sidebar-foreground")}
                class={store.routinesWorkspaceOpen() ? undefined : "opacity-80"}
              />
              <Text
                class={`flex-1 text-left text-sm ${
                  store.routinesWorkspaceOpen() ? "font-medium text-sidebar-accent-foreground" : "text-sidebar-foreground"
                }`}
              >
                {t("sidebar.routines")}
              </Text>
              <If when={store.totalUnreadRoutineCount() > 0}>
                <Text class="rounded-full bg-sidebar-primary/20 px-1.5 py-0.5 font-mono text-[10px] font-medium text-sidebar-primary">
                  {String(store.totalUnreadRoutineCount())}
                </Text>
              </If>
              <If when={store.totalUnreadRoutineCount() === 0 && store.enabledRoutineCount() > 0}>
                <Text class="rounded-full bg-sidebar-accent px-1.5 py-0.5 font-mono text-[10px] text-sidebar-foreground/80">
                  {String(store.enabledRoutineCount())}
                </Text>
              </If>
            </View>
          </Button>
        </View>
      </If>
      <If when={props.mode === "workspace" && sidebarView() === "workspace" && pinnedSessions().length > 0}>
        <View testID="pinned-sessions" class="gap-0.5 px-2 pb-1">
          <Text class="px-1 py-0.5 text-xs text-sidebar-foreground/65">{t("sidebar.pinned")}</Text>
          <Each of={pinnedSessions()} key={(session) => session.id}>
            {(session) => renderSessionRow(session, () => true)}
          </Each>
        </View>
      </If>
      <If when={props.mode === "workspace" && sidebarView() === "workspace" && globalSessions().length > 0}>
        <View testID="global-sessions" class="gap-0.5 px-2 pb-1">
          <Text class="px-1 py-0.5 text-xs text-sidebar-foreground/65">{t("sidebar.global_sessions")}</Text>
          <Each of={globalSessions()} key={(session) => session.id}>
            {(session) => renderSessionRow(session, () => true)}
          </Each>
        </View>
      </If>
      <If when={props.mode === "workspace"}>
        <View class="flex-row items-center gap-1 pl-3 pr-2 py-0.5">
          <Button
            testID="sidebar-workspaces-toggle"
            class="group flex-row items-center gap-1 py-0.5"
            onPress={() => workspacesSectionExpanded.update((open) => !open)}
          >
            <Text class="text-xs text-sidebar-foreground/65 group-hover:text-sidebar-foreground">
              {t(sidebarView() === "flat" ? "sidebar.sessions" : "sidebar.workspaces")}
            </Text>
            <AnimatedChevron
              open={workspacesSectionExpanded}
              size={12}
              color={token("sidebar-foreground")}
              class="shrink-0 opacity-60 group-hover:opacity-100"
            />
          </Button>
          <View class="flex-1" />
          <Button
            testID="sidebar-add-workspace"
            accessibilityLabel={t("sidebar.add_workspace")}
            class="h-6 w-6 items-center justify-center rounded-(--radius) hover:bg-sidebar-accent"
            onPress={() => addWorkspaceOpen.set(true)}
          >
            <Icon name="plus" size={12} color={token("sidebar-foreground")} class="opacity-75" />
          </Button>
          <If when={sidebarView() === "workspace"}>
            <Button
              testID="toggle-workspace"
              accessibilityLabel={t(workspaceExpanded() ? "sidebar.collapse_workspace" : "sidebar.expand_workspace")}
              class="h-6 w-6 items-center justify-center rounded-(--radius) hover:bg-sidebar-accent"
              onPress={() => {
                const next = !workspaceExpanded();
                workspaceExpanded.set(next);
                workspaceCollapsedMap.set({});
              }}
            >
              <Icon
                name={workspaceExpanded() ? "fold-vertical" : "unfold-vertical"}
                size={12}
                color={token("sidebar-foreground")}
                class="opacity-75"
              />
            </Button>
          </If>
          <Menu
            open={manageOpen()}
            onOpenChange={({ open: value }) => manageOpen.set(value)}
            placement="bottom"
            align="end"
            {...popupGlassProps("menu")}
            popupClass={`w-44 rounded-xl border border-border bg-popover/85 p-1 shadow-xl ${POPUP_MOTION_CLASS}`}
            trigger={
              <View role="button" testID="list-manage" class="h-6 w-6 items-center justify-center rounded-(--radius) hover:bg-sidebar-accent">
                <Icon name="sliders-horizontal" size={12} color={token("sidebar-foreground")} class="opacity-75" />
              </View>
            }
          >
            <View class="gap-0.5">
              <Text class="px-2 pb-0.5 pt-1 text-xs text-muted-foreground">{t("sidebar.view")}</Text>
              <MenuItem
                testID="list-view-flat"
                class="flex-row items-center gap-2 rounded-(--radius) px-2 py-0.5 hover:bg-accent"
                onSelect={() => {
                  sidebarView.set("flat");
                  manageOpen.set(false);
                }}
              >
                <Icon name="list" size={14} color={token("muted-foreground")} />
                <Text class="flex-1 text-sm text-foreground">{t("sidebar.view_flat")}</Text>
                <If when={sidebarView() === "flat"}>
                  <Icon name="check" size={14} color={token("foreground")} />
                </If>
              </MenuItem>
              <MenuItem
                testID="list-view-workspace"
                class="flex-row items-center gap-2 rounded-(--radius) px-2 py-0.5 hover:bg-accent"
                onSelect={() => {
                  sidebarView.set("workspace");
                  manageOpen.set(false);
                }}
              >
                <Icon name="folder-kanban" size={14} color={token("muted-foreground")} />
                <Text class="flex-1 text-sm text-foreground">{t("sidebar.group_by_workspace")}</Text>
                <If when={sidebarView() === "workspace"}>
                  <Icon name="check" size={14} color={token("foreground")} />
                </If>
              </MenuItem>
            </View>
          </Menu>
        </View>
      </If>
      <If when={props.mode === "workspace" && sidebarView() === "flat" && workspacesSectionExpanded()}>
        <List
          testID="session-list"
          each={flatSessions()}
          keyExtractor={(item) => item.id}
          class="flex-1"
          contentClass="gap-0.5 px-2 pb-1"
        >
          {(session) => renderSessionRow(session, () => true)}
        </List>
      </If>
      <If when={props.mode === "workspace" && sidebarView() === "workspace"}>
        <Scroll class="flex-1" fadingEdgeLength={{ start: 10, end: 18 }} contentClass="gap-2 px-2 pb-2">
          <Collapsible
            open={workspacesSectionExpanded()}
            reveal
            class="w-full min-w-0"
            content={
            <View testID="session-list" class="gap-1">
            <Each of={workspaceGroups()} key={(group) => group.key}>
              {(group, groupIndex) => {
                const groupSessions = () => sessionsForGroup(group());
                const linkedSessionIds = () => new Set(groupSessions().map((s) => s.id));
                const groupActiveTasks = () =>
                  group().remoteDeviceId
                    ? []
                    : store.workspaceActiveTasks(group().path).filter(
                        (task) => !task.active_session_id || !linkedSessionIds().has(task.active_session_id),
                      );
                const firstPage = () => groupSessions().slice(0, WORKSPACE_PAGE_SIZE);
                const pages = () => {
                  const remaining = groupSessions().slice(WORKSPACE_PAGE_SIZE);
                  const result: SessionMeta[][] = [];
                  for (let idx = 0; idx < remaining.length; idx += WORKSPACE_PAGE_SIZE) {
                    result.push(remaining.slice(idx, idx + WORKSPACE_PAGE_SIZE));
                  }
                  return result;
                };
                const shown = () => groupShown(group().key);
                const pageOpen = () => groupPageOpen(group().key);
                const canShowMore = () => groupSessions().length > workspaceSessionLimit(shown(), pageOpen());
                const suffix = () => (group().isCurrent ? "" : `-${groupIndex()}`);
                return (
                  <Collapsible
                    open={isGroupExpanded(group().key)}
                    reveal
                    content={
                      <View>
                        <View class="gap-0.5 pt-0.5">
                          <Each of={firstPage()} key={(session) => session.id}>
                            {(session) => renderSessionRow(session, () => false)}
                          </Each>
                        </View>
                        <Each of={pages()} key="index">
                          {(page, index) => (
                            <Collapsible
                              open={pageOpen() && shown() >= (index() + 2) * WORKSPACE_PAGE_SIZE}
                              reveal
                              content={<View class="gap-0.5 pt-0.5">
                                <Each of={page()} key={(session) => session.id}>
                                  {(session) => renderSessionRow(session, () => false)}
                                </Each>
                              </View>}
                            />
                          )}
                        </Each>
                        <If when={groupActiveTasks().length > 0}>
                          <View class="gap-0.5 pt-0.5">
                            <Each of={groupActiveTasks()} key={(task) => task.task_id}>
                              {(task) => (
                                <Button
                                  testID={`sidebar-workspace-task-${task().task_id}`}
                                  class="w-full flex-row items-center gap-1.5 rounded-(--radius) py-1 pl-8 pr-2 hover:bg-sidebar-accent"
                                  onPress={() => {
                                    if (task().active_session_id) store.openTaskDiffReview(task());
                                    else void store.openTasksWorkspace("all", task().task_id);
                                  }}
                                >
                                  <Icon
                                    name={task().execution_mode === "worktree" || task().worktree_id ? "git-branch" : "list-checks"}
                                    size={11}
                                    color={token("primary")}
                                  />
                                  <Text class="shrink-0 font-mono text-[10px] font-semibold text-primary">
                                    {taskRefLabel(task())}
                                  </Text>
                                  <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-left text-xs text-sidebar-foreground">
                                    {task().title}
                                  </Text>
                                  <Text class={`shrink-0 rounded-full px-1.5 py-0.5 text-[9px] font-medium ${taskStatusClass(task().status)}`}>
                                    {t(taskStatusLabelKey(task().status))}
                                  </Text>
                                </Button>
                              )}
                            </Each>
                          </View>
                        </If>
                        <If when={canShowMore() || pageOpen()}>
                          <View class="pl-5 pt-0.5">
                            <View class="flex-row items-center gap-3 px-2 py-0.5">
                              <If when={canShowMore()}>
                                <Button
                                  testID={`workspace-more${suffix()}`}
                                  accessibilityLabel={t("sidebar.show_more")}
                                  class="flex-row items-center gap-1 rounded-(--radius) px-1 hover:bg-sidebar-accent"
                                  onPress={() => showMoreForGroup(group().key)}
                                >
                                  <Icon name="chevron-down" size={12} color={token("muted-foreground")} />
                                  <Text class="text-xs text-muted-foreground">{t("sidebar.show_more")}</Text>
                                </Button>
                              </If>
                              <If when={canShowMore() && pageOpen()}>
                                <Text class="text-xs text-muted-foreground">·</Text>
                              </If>
                              <If when={pageOpen()}>
                                <Button
                                  testID={`workspace-collapse${suffix()}`}
                                  accessibilityLabel={t("sidebar.collapse_sessions")}
                                  class="flex-row items-center gap-1 rounded-(--radius) px-1 hover:bg-sidebar-accent"
                                  onPress={() => collapseSessionsForGroup(group().key)}
                                >
                                  <Icon name="chevron-up" size={12} color={token("muted-foreground")} />
                                  <Text class="text-xs text-muted-foreground">{t("sidebar.collapse_sessions")}</Text>
                                </Button>
                              </If>
                            </View>
                          </View>
                        </If>
                      </View>
                    }
                  >
                    {renderWorkspaceRow(group, groupIndex)}
                  </Collapsible>
                );
              }}
            </Each>
            </View>
            }
          />

          <View testID="sidebar-bots-section" class="mt-2 border-t border-sidebar-border/70 pt-2">
            <View class="flex-row items-center gap-1 pl-1 pr-0.5 pb-1">
              <Button
                testID="sidebar-bots-toggle"
                class="group flex-row items-center gap-1 py-0.5"
                onPress={() => botsSectionExpanded.update((open) => !open)}
              >
                <Text class="text-xs text-sidebar-foreground/65 group-hover:text-sidebar-foreground">
                  {t("sidebar.bots_and_channels")}
                </Text>
                <AnimatedChevron
                  open={botsSectionExpanded}
                  size={12}
                  color={token("sidebar-foreground")}
                  class="shrink-0 opacity-60 group-hover:opacity-100"
                />
              </Button>
              <View class="flex-1" />
              <Button
                testID="sidebar-quick-create-bot"
                accessibilityLabel={t("bot.quick_create.button")}
                class="h-6 w-6 items-center justify-center rounded-(--radius) hover:bg-sidebar-accent"
                onPress={() => quickCreateOpen.set(true)}
              >
                <Icon name="plus" size={12} color={token("sidebar-foreground")} class="opacity-75" />
              </Button>
              <Button
                testID="sidebar-create-channel"
                accessibilityLabel={t("team.create.title")}
                class="h-6 w-6 items-center justify-center rounded-(--radius) hover:bg-sidebar-accent"
                onPress={() => teamCreateOpen.set(true)}
              >
                <Icon name="users" size={12} color={token("sidebar-foreground")} class="opacity-75" />
              </Button>
              <Button
                testID="sidebar-manage-bots"
                accessibilityLabel={t("sidebar.manage_bots")}
                class="h-6 w-6 items-center justify-center rounded-(--radius) hover:bg-sidebar-accent"
                onPress={() => props.onNavigateSettings("bots")}
              >
                <Icon name="settings" size={12} color={token("sidebar-foreground")} class="opacity-75" />
              </Button>
            </View>
            <Collapsible
              open={botsSectionExpanded()}
              reveal
              class="w-full min-w-0"
              content={
              <View testID="bot-list" class="gap-1">
                <View testID="team-channel-list" class="gap-1">
                  <Each of={store.teamChannels()} key={(ch) => ch.channel_id}>
              {(ch) => {
                const chSelected = () => store.activeTeamChannelId() === ch().channel_id;
                const chRunning = () => store.isTeamChannelRunning(ch().channel_id);
                const chAttention = () => store.channelPendingAttention(ch().channel_id) > 0;
                const chUnread = () => store.channelUnreadCount(ch().channel_id);
                const chThreads = () => store.teamThreads()[ch().channel_id] ?? [];
                const chMembers = () =>
                  ch().member_bot_ids.map((id) => store.botById(id) ?? { bot_id: id, name: id });
                const chSubtitle = () =>
                  chMembers().map((m) => m.name).join(", ");
                const chExpanded = () => {
                  const explicit = channelExpandedMap()[ch().channel_id];
                  if (explicit !== undefined) return explicit;
                  return chThreads().length > 0;
                };
                const toggleChExpanded = () => {
                  channelExpandedMap.update((map) => ({
                    ...map,
                    [ch().channel_id]: !chExpanded(),
                  }));
                };
                return (
                  <View class="gap-0.5">
                    <ContextMenu
                      {...popupGlassProps("menu")}
                      popupClass={`w-44 rounded-xl border border-border bg-popover/85 p-1 shadow-xl ${POPUP_MOTION_CLASS}`}
                      trigger={
                        <View class="group relative">
                          <Button
                            testID={`sidebar-channel-${ch().channel_id}`}
                            selected={chSelected() && store.activeTeamThreadId() === null}
                            class="w-full flex-row items-center gap-2.5 rounded-xl px-2 py-2 hover:bg-sidebar-accent group-hover:bg-sidebar-accent group-hover:pr-9 selected:bg-sidebar-accent"
                            onPress={() => void store.openTeamChannel(ch().channel_id, null)}
                          >
                            <View class="relative shrink-0">
                              <GroupAvatarStack members={chMembers()} size={36} />
                              <If when={chAttention()}>
                                <View
                                  testID={`sidebar-channel-approval-${ch().channel_id}`}
                                  class="absolute -right-0.5 -top-0.5 h-2.5 w-2.5 rounded-full border border-sidebar"
                                  style={{ backgroundColor: token("warning") }}
                                />
                              </If>
                            </View>
                            <View class="min-w-0 flex-1 gap-0.5">
                              <View class="flex-row items-center gap-1.5">
                                <Text
                                  style={{ numberOfLines: 1 }}
                                  class={`min-w-0 flex-1 text-left text-sm ${chUnread() > 0 ? "font-semibold text-foreground" : "font-medium text-sidebar-foreground"}`}
                                >
                                  {ch().name}
                                </Text>
                                <If when={chRunning()}>
                                  <Icon name="loader-circle" size={12} class="shrink-0 animate-spin" color={token("primary")} />
                                </If>
                              </View>
                              <View class="flex-row items-center gap-1.5">
                                <Text
                                  style={{ numberOfLines: 1 }}
                                  class={`min-w-0 flex-1 text-left text-xs ${chUnread() > 0 ? "font-medium text-foreground" : "text-muted-foreground"}`}
                                >
                                  {chSubtitle()}
                                </Text>
                                <If when={!chRunning() && chUnread() > 0}>
                                  <View
                                    testID={`sidebar-channel-unread-${ch().channel_id}`}
                                    class="h-4 min-w-4 shrink-0 items-center justify-center rounded-full bg-primary px-1 group-hover:hidden"
                                  >
                                    <Text
                                      class="text-[10px] font-medium text-primary-foreground"
                                      style={{ fontVariant: ["tabular-nums"] }}
                                    >
                                      {formatBadgeCount(chUnread())}
                                    </Text>
                                  </View>
                                </If>
                              </View>
                            </View>
                          </Button>
                          <If when={chThreads().length > 0}>
                            <View class="absolute right-1.5 top-0 bottom-0 hidden flex-row items-center group-hover:flex">
                              <Button
                                testID={`sidebar-channel-toggle-${ch().channel_id}`}
                                accessibilityLabel={t("common.collapse")}
                                class="h-6 w-6 items-center justify-center rounded-(--radius) hover:bg-foreground/10"
                                onPress={toggleChExpanded}
                              >
                                <AnimatedChevron
                                  open={chExpanded}
                                  size={12}
                                  color={token("muted-foreground")}
                                />
                              </Button>
                            </View>
                          </If>
                        </View>
                      }
                    >
                      <MenuItem
                        testID={`sidebar-channel-new-thread-${ch().channel_id}`}
                        class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-accent"
                        onSelect={() => void store.createTeamThread(ch().channel_id)}
                      >
                        <Icon name="plus" size={13} color={token("muted-foreground")} />
                        <Text class="flex-1 text-sm text-foreground">{t("team.thread.new")}</Text>
                      </MenuItem>
                      <MenuSeparator class="my-0.5 h-px bg-border" />
                      <MenuItem
                        testID={`sidebar-channel-delete-${ch().channel_id}`}
                        class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-accent"
                        onSelect={() => void store.deleteTeamChannel(ch().channel_id)}
                      >
                        <Icon name="trash" size={13} color={token("destructive")} />
                        <Text class="flex-1 text-sm text-destructive">{t("team.channel.delete")}</Text>
                      </MenuItem>
                    </ContextMenu>

                    <Collapsible
                      open={chExpanded() && chThreads().length > 0}
                      reveal
                      class="w-full min-w-0"
                      content={
                      <View class="gap-0.5 pl-9 pr-1 pb-1">
                        <Button
                          testID={`sidebar-channel-main-${ch().channel_id}`}
                          selected={chSelected() && store.activeTeamThreadId() === null}
                          class="w-full flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-sidebar-accent selected:bg-sidebar-accent/80"
                          onPress={() => void store.openTeamChannel(ch().channel_id, null)}
                        >
                          <Icon
                            name="house"
                            size={12}
                            color={chSelected() && store.activeTeamThreadId() === null ? token("foreground") : token("muted-foreground")}
                          />
                          <Text
                            style={{ numberOfLines: 1 }}
                            class={`min-w-0 flex-1 text-left text-xs ${
                              chSelected() && store.activeTeamThreadId() === null
                                ? "text-foreground"
                                : "text-muted-foreground"
                            }`}
                          >
                            {t("team.thread.main")}
                          </Text>
                        </Button>
                        <Each of={chThreads()} key={(thr) => thr.thread_id}>
                          {(thr) => {
                            const activeThr = () =>
                              chSelected() && store.activeTeamThreadId() === thr().thread_id;
                            const thrKey = () => store.teamRoomKey(ch().channel_id, thr().thread_id);
                            const thrRunning = () => Boolean(store.teamStreams()[thrKey()]?.running);
                            const thrLabel = () => thr().title.trim() || t("team.thread.untitled");
                            return (
                              <View class="group/cthr relative flex-row items-center">
                                <Button
                                  testID={`sidebar-channel-thread-${thr().thread_id}`}
                                  selected={activeThr()}
                                  class="w-full flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-sidebar-accent selected:bg-sidebar-accent/80"
                                  onPress={() => void store.openTeamChannel(ch().channel_id, thr().thread_id)}
                                >
                                  <Icon
                                    name="message-square"
                                    size={12}
                                    color={activeThr() ? token("foreground") : token("muted-foreground")}
                                  />
                                  <Text
                                    style={{ numberOfLines: 1 }}
                                    class={`min-w-0 flex-1 text-left text-xs ${
                                      activeThr() ? "text-foreground" : "text-muted-foreground"
                                    }`}
                                  >
                                    {thrLabel()}
                                  </Text>
                                  <If when={thrRunning()}>
                                    <Icon name="loader-circle" size={11} class="shrink-0 animate-spin" color={token("primary")} />
                                  </If>
                                  <If when={!thrRunning()}>
                                    <Text class="shrink-0 text-[11px] text-muted-foreground group-hover/cthr:hidden">
                                      {formatSessionTime(Math.floor(thr().updated_at_ms / 1000))}
                                    </Text>
                                  </If>
                                </Button>
                                <Button
                                  testID={`sidebar-channel-thread-delete-${thr().thread_id}`}
                                  accessibilityLabel={t("team.thread.delete")}
                                  class="absolute right-1 hidden h-5 w-5 items-center justify-center rounded hover:bg-foreground/10 group-hover/cthr:flex"
                                  onPress={() => void store.deleteTeamThread(ch().channel_id, thr().thread_id)}
                                >
                                  <Icon name="x" size={11} color={token("muted-foreground")} />
                                </Button>
                              </View>
                            );
                          }}
                        </Each>
                      </View>
                      }
                    />
                  </View>
                );
              }}
            </Each>
          </View>

          <Each of={store.bots()} key={(bot) => bot.bot_id}>
            {(bot) => {
              const threads = () => store.botThreads(bot().bot_id);
              const mainThread = () => store.mainSessionForBot(bot().bot_id);
              const latestThread = () => {
                const list = threads();
                if (list.length === 0) return null;
                return [...list].sort((a, b) => b.updated_at - a.updated_at)[0] ?? null;
              };
              const running = () => threads().some((s) => store.running()[s.id]);
              const pendingAttention = () => store.botPendingAttention(bot().bot_id) > 0;
              const unreadCount = () => store.botUnreadCount(bot().bot_id);
              const selected = () => store.activeTeamChannelId() === null && activeBotId() === bot().bot_id;
              const subtitle = () => latestThread()?.title || bot().description || t("bot.contact.ready");
              const isExpanded = () => {
                const explicit = botExpandedMap()[bot().bot_id];
                if (explicit !== undefined) return explicit;
                return threads().length > 1;
              };
              const toggleExpanded = () => {
                botExpandedMap.update((map) => ({
                  ...map,
                  [bot().bot_id]: !isExpanded(),
                }));
              };
              return (
                <View class="gap-0.5">
                  <ContextMenu
                    {...popupGlassProps("menu")}
                    popupClass={`w-48 rounded-xl border border-border bg-popover/85 p-1 shadow-xl ${POPUP_MOTION_CLASS}`}
                    trigger={
                      <View class="group relative">
                        <Button
                          testID={`sidebar-bot-${bot().bot_id}`}
                          selected={selected()}
                          class="w-full flex-row items-center gap-2.5 rounded-xl px-2 py-2 hover:bg-sidebar-accent group-hover:bg-sidebar-accent group-hover:pr-9 selected:bg-sidebar-accent"
                          onPress={() => store.openBotContact(bot().bot_id)}
                        >
                          <View class="relative shrink-0">
                            <BotAvatar bot={bot()} size="md" />
                            <If when={pendingAttention()}>
                              <View
                                testID={`sidebar-bot-approval-${bot().bot_id}`}
                                class="absolute -right-0.5 -top-0.5 h-2.5 w-2.5 rounded-full border border-sidebar"
                                style={{ backgroundColor: token("warning") }}
                              />
                            </If>
                          </View>
                          <View class="min-w-0 flex-1 gap-0.5">
                            <View class="flex-row items-center gap-1.5">
                              <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-left text-sm font-medium text-sidebar-foreground">
                                {bot().name}
                              </Text>
                              <If when={running()}>
                                <Icon name="loader-circle" size={12} class="shrink-0 animate-spin" color={token("primary")} />
                              </If>
                              <If when={!running() && latestThread() !== null}>
                                <Text class="shrink-0 text-[11px] text-muted-foreground group-hover:hidden">
                                  {formatSessionTime(latestThread()!.updated_at)}
                                </Text>
                              </If>
                            </View>
                            <View class="flex-row items-center gap-1.5">
                              <Text
                                style={{ numberOfLines: 1 }}
                                class={`min-w-0 flex-1 text-left text-xs ${unreadCount() > 0 ? "font-medium text-foreground" : "text-muted-foreground"}`}
                              >
                                {subtitle()}
                              </Text>
                              <If when={unreadCount() > 0}>
                                <View
                                  testID={`sidebar-bot-unread-${bot().bot_id}`}
                                  class="h-4 min-w-4 shrink-0 items-center justify-center rounded-full bg-primary px-1 group-hover:hidden"
                                >
                                  <Text
                                    class="text-[10px] font-medium text-primary-foreground"
                                    style={{ fontVariant: ["tabular-nums"] }}
                                  >
                                    {formatBadgeCount(unreadCount())}
                                  </Text>
                                </View>
                              </If>
                            </View>
                          </View>
                        </Button>
                        <If when={threads().length > 0}>
                          <View class="absolute right-1.5 top-0 bottom-0 hidden flex-row items-center group-hover:flex">
                            <Button
                              testID={`sidebar-bot-toggle-${bot().bot_id}`}
                              accessibilityLabel={t("common.collapse")}
                              class="h-6 w-6 items-center justify-center rounded-(--radius) hover:bg-foreground/10"
                              onPress={toggleExpanded}
                            >
                              <AnimatedChevron
                                open={isExpanded}
                                size={12}
                                color={token("muted-foreground")}
                              />
                            </Button>
                          </View>
                        </If>
                      </View>
                    }
                  >
                    <MenuItem
                      testID={`sidebar-bot-menu-inspect-${bot().bot_id}`}
                      class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-accent"
                      onSelect={() => {
                        store.openBotContact(bot().bot_id);
                        store.openBotInspector(bot().bot_id);
                      }}
                    >
                      <Icon name="sliders-horizontal" size={13} color={token("muted-foreground")} />
                      <Text class="flex-1 text-sm text-foreground">{t("bot.inspector.open")}</Text>
                    </MenuItem>
                    <MenuItem
                      testID={`sidebar-bot-menu-thread-${bot().bot_id}`}
                      class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-accent"
                      onSelect={() => store.newBotSideThread(bot().bot_id)}
                    >
                      <Icon name="plus" size={13} color={token("muted-foreground")} />
                      <Text class="flex-1 text-sm text-foreground">{t("bot.side_thread.new")}</Text>
                    </MenuItem>
                    <If when={!bot().builtin}>
                      <MenuSeparator class="my-0.5 h-px bg-border" />
                      <MenuItem
                        testID={`sidebar-bot-menu-delete-${bot().bot_id}`}
                        class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-accent"
                        onSelect={() => store.deleteBot(bot().bot_id)}
                      >
                        <Icon name="trash" size={13} color={token("destructive")} />
                        <Text class="flex-1 text-sm text-destructive">{t("settings.bots.delete")}</Text>
                      </MenuItem>
                    </If>
                  </ContextMenu>

                  <Collapsible
                    open={isExpanded() && threads().length > 0}
                    reveal
                    class="w-full min-w-0"
                    content={
                    <View class="gap-0.5 pl-9 pr-1 pb-1">
                      <Each of={threads()} key={(thread) => thread.id}>
                        {(thread) => {
                          const isMain = () => thread().id === mainThread()?.id;
                          const isActiveThread = () =>
                            store.activeTeamChannelId() === null && (store.loadingSessionId() ?? store.current()) === thread().id;
                          const threadUnread = () => store.sessionUnreadCount(thread().id);
                          const threadRunning = () => Boolean(store.running()[thread().id]);
                          const label = () =>
                            isMain()
                              ? t("bot.side_thread.main")
                              : (thread().title || t("bot.side_thread.untitled"));
                          return (
                            <View class="group/thread relative flex-row items-center">
                              <Button
                                testID={`sidebar-bot-thread-${thread().id}`}
                                selected={isActiveThread()}
                                class="w-full flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-sidebar-accent selected:bg-sidebar-accent/80"
                                onPress={() => {
                                  store.activeTeamChannelId.set(null);
                                  store.workMode.set("bot");
                                  store.openSession(thread().id);
                                }}
                              >
                                <Icon
                                  name={isMain() ? "house" : "message-square"}
                                  size={12}
                                  color={isActiveThread() ? token("foreground") : token("muted-foreground")}
                                />
                                <Text
                                  style={{ numberOfLines: 1 }}
                                  class={`min-w-0 flex-1 text-left text-xs ${
                                    isActiveThread() || threadUnread() > 0
                                      ? "text-foreground"
                                      : "text-muted-foreground"
                                  }`}
                                >
                                  {label()}
                                </Text>
                                <If when={threadRunning()}>
                                  <Icon name="loader-circle" size={11} class="shrink-0 animate-spin" color={token("primary")} />
                                </If>
                                <If when={!threadRunning()}>
                                  <Text class={`shrink-0 text-[11px] text-muted-foreground ${!isMain() ? "group-hover/thread:hidden" : ""}`}>
                                    {formatSessionTime(thread().updated_at)}
                                  </Text>
                                </If>
                              </Button>
                              <If when={!isMain()}>
                                <Button
                                  testID={`sidebar-bot-thread-close-${thread().id}`}
                                  accessibilityLabel={t("bot.side_thread.close")}
                                  class="absolute right-1 hidden h-5 w-5 items-center justify-center rounded hover:bg-foreground/10 group-hover/thread:flex"
                                  onPress={() => store.closeBotSideThread(bot().bot_id, thread().id)}
                                >
                                  <Icon name="x" size={11} color={token("muted-foreground")} />
                                </Button>
                              </If>
                            </View>
                          );
                        }}
                      </Each>
                    </View>
                    }
                  />
                </View>
              );
            }}
          </Each>
              </View>
              }
            />
          </View>
        </Scroll>
      </If>
      <If when={props.mode === "settings"}>
        <View testID="settings-navigation" class="min-h-0 flex-1">
          <View class="px-2 pb-1 pt-2">
            <View class="relative flex-row items-center">
              <Icon
                name="search"
                size={13}
                color={token("muted-foreground")}
                class="absolute left-2.5 top-1/2 -translate-y-1/2"
              />
              <Input
                testID="settings-search-input"
                value={settingsQuery()}
                placeholder={t("settings.search.placeholder")}
                accessibilityLabel={t("settings.search.placeholder")}
                onChange={({ value }) => settingsQuery.set(value)}
                onSubmit={() => {
                  const first = searchSettingsEntries(settingsQuery())[0];
                  if (!first) return;
                  if (props.onNavigateSettingsTarget) {
                    props.onNavigateSettingsTarget(first.target);
                  } else {
                    props.onNavigateSettings(first.target.page);
                  }
                  settingsQuery.set("");
                }}
                class="h-8 w-full rounded-(--radius) border border-sidebar-border bg-background/70 pl-8 pr-7 selection:bg-foreground text-xs text-sidebar-foreground placeholder:text-muted-foreground"
              />
              <If when={settingsQuery().trim().length > 0}>
                <Button
                  testID="settings-search-clear"
                  accessibilityLabel={t("settings.search.clear")}
                  class="absolute right-1.5 top-1/2 h-5 w-5 -translate-y-1/2 items-center justify-center rounded hover:bg-sidebar-accent"
                  onPress={() => settingsQuery.set("")}
                >
                  <Icon name="x" size={12} color={token("muted-foreground")} />
                </Button>
              </If>
            </View>
          </View>
          <Scroll class="min-h-0 flex-1" fadingEdgeLength={{ start: 6, end: 12 }}>
            <If when={settingsQuery().trim().length > 0}>
              <View testID="settings-search-results" class="gap-1 p-2">
                <If when={searchSettingsEntries(settingsQuery()).length === 0}>
                  <Text class="px-2 py-4 text-center text-xs text-muted-foreground">
                    {t("settings.search.empty")}
                  </Text>
                </If>
                <Each of={searchSettingsEntries(settingsQuery())} key={(entry) => entry.id}>
                  {(entry) => (
                    <Button
                      testID={`settings-search-result-${entry().id}`}
                      class="flex-row items-start gap-2 rounded-(--radius) px-2.5 py-2 hover:bg-sidebar-accent"
                      onPress={() => {
                        if (props.onNavigateSettingsTarget) {
                          props.onNavigateSettingsTarget(entry().target);
                        } else {
                          props.onNavigateSettings(entry().target.page);
                        }
                        settingsQuery.set("");
                      }}
                    >
                      <Icon name={entry().icon} size={14} class="mt-0.5 shrink-0" />
                      <View class="min-w-0 flex-1 gap-0.5">
                        <Text style={{ numberOfLines: 1 }} class="text-sm text-sidebar-foreground">
                          {t(entry().titleKey)}
                        </Text>
                        <Text style={{ numberOfLines: 1 }} class="text-[11px] text-muted-foreground">
                          {formatSettingsBreadcrumb(entry())}
                        </Text>
                      </View>
                    </Button>
                  )}
                </Each>
              </View>
            </If>
            <If when={settingsQuery().trim().length === 0}>
              <View class="gap-4 p-2">
                <Each of={SETTINGS_GROUPS} key={(group) => group.id}>
                  {(group) => (
                    <View testID={`settings-group-${group().id}`} class="gap-1">
                      <Text class="px-2 pb-1 pt-1 text-[11px] font-medium text-sidebar-foreground/65">
                        {t(group().titleKey)}
                      </Text>
                      <Each of={group().items} key={(item) => item.id}>
                        {(item) => (
                          <Button
                            testID={`settings-${item().id}`}
                            selected={props.settingsPage === item().id}
                            accessibilityLabel={t("sidebar.open_page", { name: t(item().titleKey) })}
                            class="flex-row items-center gap-2 rounded-(--radius) px-3 py-2 hover:bg-sidebar-accent selected:bg-sidebar-accent"
                            onPress={() => props.onNavigateSettings(item().id)}
                          >
                            <Icon name={item().icon} size={15} color={token("sidebar-foreground")} class="opacity-80" />
                            <Text class="text-sm text-sidebar-foreground">{t(item().titleKey)}</Text>
                          </Button>
                        )}
                      </Each>
                    </View>
                  )}
                </Each>
              </View>
            </If>
          </Scroll>
        </View>
      </If>
      <If when={props.mode === "workspace" && (props.uiExtensions?.sidebarSections().length ?? 0) > 0}>
        <View testID="sidebar-extension-sections" class="gap-1.5 border-t border-sidebar-border px-2 py-2">
          <Each of={props.uiExtensions?.sidebarSections() ?? []} key={(section) => section.id}>
            {(section) => (
              <View testID={`sidebar-extension-${section().id}`} class="gap-1">
                <Text class="px-1 text-[11px] font-medium text-sidebar-foreground/65">
                  {resolveLocalizedLabel(section().title, appLocale())}
                </Text>
                <ExtensionBoundary
                  extensionId={section().extensionId}
                  slot={`sidebar:${section().id}`}
                  render={() =>
                    section().render({
                      api: props.uiExtensions!.apiFor(section().extensionId),
                      extensionId: section().extensionId,
                    })
                  }
                />
              </View>
            )}
          </Each>
        </View>
      </If>
      <If when={props.mode === "workspace" && updater.showBanner()}>
        <View testID="sidebar-update-banner" class="px-2 pb-1.5">
          <View class="flex-row items-center gap-1 rounded-lg border border-primary/35 bg-primary/10 px-2 py-1.5">
            <Button
              testID="sidebar-update-action"
              accessibilityLabel={t("sidebar.update.open_updater")}
              class="min-w-0 flex-1 flex-row items-center gap-2"
              onPress={() => {
                if (props.onOpenUpdateSettings) {
                  props.onOpenUpdateSettings();
                } else {
                  props.onOpenSettings();
                }
              }}
            >
              <Icon
                name={updater.downloaded() ? "refresh-cw" : "download"}
                size={13}
                color={token("primary")}
              />
              <Text
                style={{ numberOfLines: 1 }}
                class="min-w-0 flex-1 text-left text-xs font-medium text-sidebar-foreground"
              >
                {updater.downloading()
                  ? t("sidebar.update.downloading", {
                      version: updater.available()!.version,
                      percent: String(Math.round(updater.progressRatio() * 100)),
                    })
                  : updater.downloaded()
                    ? t("sidebar.update.ready", { version: updater.available()!.version })
                    : t("sidebar.update.available", { version: updater.available()!.version })}
              </Text>
            </Button>
            <If when={!updater.downloading()}>
              <Button
                testID="sidebar-update-dismiss"
                accessibilityLabel={t("sidebar.update.dismiss")}
                tooltip={
                  <Tooltip delay={250} class="rounded-md border border-border bg-popover px-2 py-1 shadow-lg">
                    <Text class="text-xs text-foreground">{t("sidebar.update.dismiss")}</Text>
                  </Tooltip>
                }
                class="h-5 w-5 shrink-0 items-center justify-center rounded hover:bg-sidebar-accent"
                onPress={() => updater.dismissBanner()}
              >
                <Icon name="x" size={11} color={token("sidebar-foreground")} class="opacity-70" />
              </Button>
            </If>
          </View>
        </View>
      </If>
      <View class="flex-row items-center gap-1 border-t border-sidebar-border p-2">
        <If
          when={
            props.mode === "workspace"
            && (Boolean(store.relayStatus()?.configured) || store.activeDevice() !== null || Boolean(props.desktopConn))
          }
        >
          <View class="min-w-0 flex-1">
          <Menu
            open={deviceMenuOpen()}
            onOpenChange={({ open: value }) => {
              deviceMenuOpen.set(value);
              if (value) {
                if (props.desktopConn && !props.desktopConn.localDaemonRunning()) {
                  void props.desktopConn.refreshClientRelayDevices();
                } else {
                  void store.refreshRelayDevices();
                }
              }
            }}
            placement="top"
            align="start"
            {...popupGlassProps("menu")}
            popupClass={`w-60 rounded-xl border border-border bg-popover/85 p-1 shadow-xl ${POPUP_MOTION_CLASS}`}
            trigger={
              <View
                role="button"
                testID="device-switcher"
                accessibilityLabel={t("sidebar.device.label")}
                tooltip={
                  <Tooltip delay={250} class="rounded-md border border-border bg-popover px-2 py-1 shadow-lg">
                    <Text class="text-xs text-foreground">{t("sidebar.device.label")}</Text>
                  </Tooltip>
                }
                class="h-8 w-full flex-row items-center gap-2 rounded-(--radius) px-2 hover:bg-sidebar-accent"
              >
                <Icon
                  name={
                    props.desktopConn?.mode() === "lan" || store.activeDevice()
                      ? "wifi"
                      : "terminal"
                  }
                  size={14}
                  color={
                    props.desktopConn?.mode() === "lan" || store.activeDevice()
                      ? token("sidebar-primary")
                      : token("sidebar-foreground")
                  }
                  class={props.desktopConn?.mode() === "lan" || store.activeDevice() ? undefined : "opacity-80"}
                />
                <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-left text-xs text-sidebar-foreground">
                  {store.switchingDevice() || props.desktopConn?.busy()
                    ? t("sidebar.device.switching")
                    : (props.desktopConn?.mode() === "lan"
                      ? (props.desktopConn.activeLanHost()?.name ?? t("sidebar.device.lan_badge"))
                      : (store.activeDevice()?.name ?? t("sidebar.device.local_short")))}
                </Text>
                <If when={props.desktopConn?.mode() === "lan"}>
                  <Text class="rounded bg-primary/15 px-1 text-[10px] text-primary">
                    {t("sidebar.device.lan_badge")}
                  </Text>
                </If>
                <If when={props.desktopConn?.mode() !== "lan" && store.activeDevice() !== null}>
                  <Text class="rounded bg-primary/15 px-1 text-[10px] text-primary">
                    {t("sidebar.device.remote_badge")}
                  </Text>
                </If>
              </View>
            }
          >
            <View class="gap-0.5">
              <If when={!props.desktopConn || props.desktopConn.localDaemonRunning()}>
                <MenuItem
                  testID="device-switch-local"
                  class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-accent"
                  onSelect={() => {
                    deviceMenuOpen.set(false);
                    if (props.desktopConn && props.desktopConn.mode() !== "local") {
                      void props.desktopConn.startLocalDaemon();
                    } else {
                      void store.selectDevice(null);
                    }
                  }}
                >
                  <Icon name="terminal" size={14} color={token("muted-foreground")} />
                  <Text class="flex-1 text-sm text-foreground">{t("sidebar.device.local")}</Text>
                  <If when={store.activeDevice() === null && props.desktopConn?.mode() !== "lan"}>
                    <Icon name="check" size={14} color={token("foreground")} />
                  </If>
                </MenuItem>
              </If>
              <If when={Boolean(props.desktopConn && !props.desktopConn.localDaemonRunning())}>
                <MenuItem
                  testID="device-start-local"
                  class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-accent"
                  onSelect={() => {
                    deviceMenuOpen.set(false);
                    void props.desktopConn?.startLocalDaemon();
                  }}
                >
                  <Icon name="terminal" size={14} color={token("primary")} />
                  <Text class="flex-1 text-sm text-foreground">{t("sidebar.device.start_local")}</Text>
                </MenuItem>
              </If>
              <Each
                of={
                  props.desktopConn && !props.desktopConn.localDaemonRunning()
                    ? props.desktopConn.clientRelayDevices()
                    : store
                        .relayDevices()
                        .filter(
                          (d) =>
                            d.device_id !== store.relayStatus()?.device_id
                            && d.arch !== "mobile"
                            && d.os !== "android"
                            && d.os !== "ios",
                        )
                }
                key={(device) => device.device_id}
              >
                {(device) => (
                  <MenuItem
                    testID={`device-switch-${device().device_id}`}
                    disabled={!device().online}
                    class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-accent disabled:opacity-40"
                    onSelect={() => {
                      if (!device().online) return;
                      deviceMenuOpen.set(false);
                      if (props.desktopConn && !props.desktopConn.localDaemonRunning()) {
                        void props.desktopConn.connectClientRelayDevice(device());
                      } else {
                        void store.selectDevice(device());
                      }
                    }}
                  >
                    <Icon
                      name={device().online ? "wifi" : "wifi-off"}
                      size={14}
                      color={device().online ? token("primary") : token("muted-foreground")}
                    />
                    <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm text-foreground">
                      {device().name}
                    </Text>
                    <If when={!device().online}>
                      <Text class="text-[10px] text-muted-foreground">{t("sidebar.device.offline")}</Text>
                    </If>
                    <If when={store.activeDevice()?.device_id === device().device_id}>
                      <Icon name="check" size={14} color={token("foreground")} />
                    </If>
                  </MenuItem>
                )}
              </Each>
              <If when={Boolean(props.desktopConn && props.desktopConn.lanHosts().length > 0)}>
                <Each of={props.desktopConn!.lanHosts()} key={(h) => h.url}>
                  {(host) => (
                    <MenuItem
                      testID={`device-switch-lan-${host().id}`}
                      class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-accent"
                      onSelect={() => {
                        deviceMenuOpen.set(false);
                        void props.desktopConn?.connectLanHost(host());
                      }}
                    >
                      <Icon name="wifi" size={14} color={token("primary")} />
                      <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm text-foreground">
                        {host().name}
                      </Text>
                      <Text class="text-[10px] text-muted-foreground">{t("sidebar.device.lan_badge")}</Text>
                      <If when={props.desktopConn?.mode() === "lan" && props.desktopConn?.activeLanHost()?.url === host().url}>
                        <Icon name="check" size={14} color={token("foreground")} />
                      </If>
                    </MenuItem>
                  )}
                </Each>
              </If>
              <MenuSeparator class="my-0.5 h-px bg-border" />
              <If when={Boolean(props.desktopConn)}>
                <MenuItem
                  testID="device-switch-connection"
                  class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-accent"
                  onSelect={() => {
                    deviceMenuOpen.set(false);
                    props.desktopConn?.openPicker();
                  }}
                >
                  <Icon name="globe" size={14} color={token("muted-foreground")} />
                  <Text class="flex-1 text-sm text-foreground">{t("sidebar.device.switch_connection")}</Text>
                </MenuItem>
              </If>
              <MenuItem
                testID="device-manage-remote"
                class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1 hover:bg-accent"
                onSelect={() => {
                  deviceMenuOpen.set(false);
                  store.openSettingsTarget("remote");
                }}
              >
                <Icon name="settings" size={14} color={token("muted-foreground")} />
                <Text class="flex-1 text-sm text-foreground">{t("sidebar.device.manage")}</Text>
              </MenuItem>
            </View>
          </Menu>
          </View>
          <Button
            testID="settings-open"
            accessibilityLabel={t("sidebar.open_settings")}
            tooltip={
              <Tooltip delay={250} class="rounded-md border border-border bg-popover px-2 py-1 shadow-lg">
                <Text class="text-xs text-foreground">
                  {updater.available()
                    ? t("sidebar.update.settings_tooltip", { version: updater.available()!.version })
                    : t("sidebar.settings")}
                </Text>
              </Tooltip>
            }
            class="relative h-8 w-8 shrink-0 items-center justify-center rounded-(--radius) hover:bg-sidebar-accent active:bg-accent"
            onPress={props.onOpenSettings}
          >
            <Icon name="settings" size={15} color={token("sidebar-foreground")} class="opacity-80" />
            <If when={Boolean(updater.available())}>
              <View
                testID="settings-update-dot"
                class="pointer-events-none absolute right-1.5 top-1.5 h-2 w-2 rounded-full bg-primary"
              />
            </If>
          </Button>
        </If>
        <If
          when={
            !(
              props.mode === "workspace"
              && (Boolean(store.relayStatus()?.configured) || store.activeDevice() !== null || Boolean(props.desktopConn))
            )
          }
        >
          <Button
            testID={props.mode === "settings" ? "settings-back" : "settings-open"}
            accessibilityLabel={t(props.mode === "settings" ? "sidebar.return_workspace" : "sidebar.open_settings")}
            class="h-8 flex-1 flex-row items-center gap-2 rounded-(--radius) px-2 hover:bg-sidebar-accent active:bg-accent"
            onPress={props.mode === "settings" ? props.onBackSettings : props.onOpenSettings}
          >
            <Icon name="settings" size={15} color={token("sidebar-foreground")} class="opacity-80" />
            <Text class="text-sm text-sidebar-foreground">{t(props.mode === "settings" ? "sidebar.return_workspace" : "sidebar.settings")}</Text>
          </Button>
        </If>
      </View>
      <SkinSurfaceDecorators ui={props} target="sidebar" layer="above" />
      <BotQuickCreateDialog
        {...props}
        open={quickCreateOpen()}
        onClose={() => quickCreateOpen.set(false)}
      />
      <TeamCreateDialog
        {...props}
        open={teamCreateOpen()}
        onClose={() => teamCreateOpen.set(false)}
      />
      <If when={addWorkspaceOpen()}>
        <DirectoryPicker
          {...props}
          initialPath={store.activeWorkspacePath() || null}
          onSelect={(path, remoteDeviceId) => {
            store.addWorkspace(path, remoteDeviceId ?? null);
            workspacesSectionExpanded.set(true);
            if (!store.current()) {
              store.selectHeroWorkspace(path, remoteDeviceId ?? null);
            }
            addWorkspaceOpen.set(false);
          }}
          onClose={() => addWorkspaceOpen.set(false)}
        />
      </If>
    </View>
  );
}
