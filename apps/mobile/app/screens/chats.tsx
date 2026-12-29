import { List, Scroll, Text, View, effect, safeArea, signal, token } from "nsh";
import { Button, Input, Sheet, Switch } from "nsh/base";
import {
  formatCompactDuration,
  sessionWorkspacePath,
  t,
  workspaceName,
  type SessionMeta,
} from "../../../../packages/client-core";
import { Icon } from "../components/icon";
import type { MobileAppController } from "../connection";

type ChatListRow =
  | {
      kind: "header";
      id: string;
      groupKey: string;
      label: string;
      count: number;
      isPinned?: boolean;
      isArchived?: boolean;
      workspacePath?: string;
    }
  | {
      kind: "session";
      id: string;
      session: SessionMeta;
    };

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
  const useWorktree = signal(false);
  const refreshing = signal(false);
  const collapsedGroups = signal<Record<string, boolean>>({});
  const showArchived = signal(false);

  // Session management sheet state
  const managedSessionId = signal<string | null>(null);
  const renaming = signal(false);
  const renameDraft = signal("");
  const confirmDelete = signal(false);

  // Auto-open newly created session once daemon emits SessionReady and updates `store.current()`.
  const awaitingNewSession = signal<string | null>(null);
  effect(() => {
    const waitingPrev = awaitingNewSession();
    const cur = store.current();
    if (waitingPrev !== null && cur && cur !== waitingPrev) {
      queueMicrotask(() => {
        if (awaitingNewSession() !== waitingPrev) return;
        awaitingNewSession.set(null);
        props.onOpenSession(cur);
      });
    }
  });

  const managedSession = (): SessionMeta | null => {
    const id = managedSessionId();
    if (!id) return null;
    return store.sessions().find((s) => s.id === id)
      ?? store.archivedSessions().find((s) => s.id === id)
      ?? null;
  };

  const closeManageSheet = () => {
    managedSessionId.set(null);
    renaming.set(false);
    renameDraft.set("");
    confirmDelete.set(false);
  };

  const openManageSheet = (session: SessionMeta) => {
    controller.hapticSelect();
    managedSessionId.set(session.id);
    renaming.set(false);
    renameDraft.set(session.title || "");
    confirmDelete.set(false);
  };

  const toggleGroup = (groupKey: string) => {
    controller.hapticSelect();
    collapsedGroups.update((all) => ({ ...all, [groupKey]: !all[groupKey] }));
  };

  const triggerCreateSession = (workspacePath?: string, worktree = false) => {
    controller.hapticImpact("light");
    newSheetOpen.set(false);
    useWorktree.set(false);
    awaitingNewSession.set(store.current() ?? "");
    store.createSession(workspacePath && workspacePath !== "." ? workspacePath : undefined, null, worktree);
  };

  const listRows = (): ChatListRow[] => {
    const q = query().trim().toLowerCase();
    const searching = q.length > 0;
    const matchesQuery = (s: SessionMeta) => {
      if (!searching) return true;
      const title = (s.title || "").toLowerCase();
      const ws = workspaceName(sessionWorkspacePath(s)).toLowerCase();
      return title.includes(q) || ws.includes(q);
    };

    const isRegularSession = (s: SessionMeta) => !s.bot_id && !s.channel_id;
    const active = store.sessions().filter((s) => isRegularSession(s) && !s.archived && matchesQuery(s));
    const archivedMap = new Map<string, SessionMeta>();
    for (const s of [...store.sessions(), ...store.archivedSessions()]) {
      if (isRegularSession(s) && s.archived && matchesQuery(s)) {
        archivedMap.set(s.id, s);
      }
    }
    const archived = [...archivedMap.values()];

    const sortByRecent = (a: SessionMeta, b: SessionMeta) => b.updated_at - a.updated_at;
    const rows: ChatListRow[] = [];

    // 1. Pinned section
    const pinned = active.filter((s) => s.pinned).sort(sortByRecent);
    if (pinned.length > 0) {
      const groupKey = "pinned";
      const collapsed = !searching && Boolean(collapsedGroups()[groupKey]);
      rows.push({
        kind: "header",
        id: "hdr-pinned",
        groupKey,
        label: t("mobile.chats.pinned_section"),
        count: pinned.length,
        isPinned: true,
      });
      if (!collapsed) {
        for (const session of pinned) {
          rows.push({ kind: "session", id: `sess-${session.id}`, session });
        }
      }
    }

    // 2. Workspace-grouped sections (non-pinned active sessions)
    const unpinned = active.filter((s) => !s.pinned);
    const groups = new Map<string, { label: string; workspacePath?: string; sessions: SessionMeta[]; latest: number }>();
    for (const session of unpinned) {
      const wsPath = session.global ? "" : sessionWorkspacePath(session);
      const key = wsPath ? `ws:${wsPath}` : "ws:__global__";
      let entry = groups.get(key);
      if (!entry) {
        entry = {
          label: wsPath ? workspaceName(wsPath) : t("mobile.chats.global_sessions"),
          workspacePath: wsPath || undefined,
          sessions: [],
          latest: 0,
        };
        groups.set(key, entry);
      }
      entry.sessions.push(session);
      if (session.updated_at > entry.latest) entry.latest = session.updated_at;
    }

    const sortedGroups = [...groups.entries()].sort((a, b) => b[1].latest - a[1].latest);
    for (const [groupKey, group] of sortedGroups) {
      const collapsed = !searching && Boolean(collapsedGroups()[groupKey]);
      rows.push({
        kind: "header",
        id: `hdr-${groupKey}`,
        groupKey,
        label: group.label,
        count: group.sessions.length,
        workspacePath: group.workspacePath,
      });
      if (!collapsed) {
        for (const session of group.sessions.sort(sortByRecent)) {
          rows.push({ kind: "session", id: `sess-${session.id}`, session });
        }
      }
    }

    // 3. Archived section (collapsed by default unless user toggles or searches)
    if (archived.length > 0) {
      const expanded = searching || showArchived();
      rows.push({
        kind: "header",
        id: "hdr-archived",
        groupKey: "archived",
        label: t("mobile.chats.show_archived", { count: archived.length }),
        count: archived.length,
        isArchived: true,
      });
      if (expanded) {
        for (const session of archived.sort(sortByRecent)) {
          rows.push({ kind: "session", id: `sess-${session.id}`, session });
        }
      }
    }

    return rows;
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
    triggerCreateSession(ws, useWorktree());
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

      {/* Workspace-Grouped Session List */}
      <List<ChatListRow>
        testID="mobile-session-list"
        class="flex-1"
        each={listRows()}
        keyExtractor={(row) => row.id}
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
        {(row) => (
          <View class="w-full">
            {/* Group Header Row */}
            <If when={row().kind === "header"}>
              {() => {
                const hdr = () => row() as Extract<ChatListRow, { kind: "header" }>;
                const isCollapsed = () =>
                  hdr().isArchived
                    ? !showArchived() && query().trim().length === 0
                    : query().trim().length === 0 && Boolean(collapsedGroups()[hdr().groupKey]);
                return (
                  <View class="flex-row items-center gap-1 px-4 pb-1 pt-3">
                    <Button
                      testID={`mobile-group-${hdr().groupKey}`}
                      class="min-w-0 flex-1 flex-row items-center gap-1.5 py-1"
                      onPress={() => {
                        if (hdr().isArchived) {
                          controller.hapticSelect();
                          showArchived.update((v) => !v);
                        } else {
                          toggleGroup(hdr().groupKey);
                        }
                      }}
                    >
                      <Icon
                        name={isCollapsed() ? "chevron-right" : "chevron-down"}
                        size={13}
                        color={token("muted-foreground")}
                      />
                      <Icon
                        name={hdr().isPinned ? "pin" : hdr().isArchived ? "archive" : "folder"}
                        size={13}
                        color={token("muted-foreground")}
                      />
                      <Text style={{ numberOfLines: 1 }} class="min-w-0 shrink text-xs font-semibold text-muted-foreground">
                        {hdr().label}
                      </Text>
                      <If when={!hdr().isArchived}>
                        <Text class="shrink-0 text-[11px] text-muted-foreground/70">{String(hdr().count)}</Text>
                      </If>
                    </Button>
                    <If when={Boolean(hdr().workspacePath)}>
                      <Button
                        testID={`mobile-group-new-${hdr().label}`}
                        accessibilityLabel={t("mobile.chats.new_session")}
                        class="h-7 w-7 shrink-0 items-center justify-center rounded-full"
                        onPress={() => triggerCreateSession(hdr().workspacePath)}
                      >
                        <Icon name="plus" size={14} color={token("muted-foreground")} />
                      </Button>
                    </If>
                  </View>
                );
              }}
            </If>

            {/* Session Row */}
            <If when={row().kind === "session"}>
              {() => {
                const session = () => (row() as Extract<ChatListRow, { kind: "session" }>).session;
                const isRunning = () => Boolean(store.running()[session().id]);
                const hasApproval = () => (store.approvals()[session().id]?.length ?? 0) > 0;
                const hasQuestion = () => Boolean(store.questions()[session().id]);
                const wsLabel = () => {
                  const path = sessionWorkspacePath(session());
                  return session().global || !path ? t("mobile.chats.global_sessions") : workspaceName(path);
                };
                return (
                  <View class="mx-3 flex-row items-center gap-1 border-b border-border/45 pl-2 pr-1">
                    <Button
                      testID={`mobile-session-row-${session().id}`}
                      class="min-w-0 flex-1 py-3"
                      onPress={() => {
                        controller.hapticSelect();
                        props.onOpenSession(session().id);
                      }}
                    >
                      <View class="min-w-0 flex-1 gap-0.5">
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
                          <If when={session().pinned || session().archived}>
                            <Text style={{ numberOfLines: 1 }} class="min-w-0 shrink text-xs text-muted-foreground">
                              {wsLabel()}
                            </Text>
                          </If>
                          <If when={hasApproval()}>
                            <Text class="text-[11px] font-medium text-warning">
                              {t("mobile.chats.approval_badge")}
                            </Text>
                          </If>
                          <If when={!hasApproval() && hasQuestion()}>
                            <Text class="text-[11px] font-medium text-info">
                              {t("mobile.chats.question_badge")}
                            </Text>
                          </If>
                          <If when={!hasApproval() && !hasQuestion() && isRunning()}>
                            <Text class="text-[11px] text-muted-foreground">
                              {t("mobile.chats.running_badge")}
                            </Text>
                          </If>
                        </View>
                      </View>
                    </Button>
                    <Button
                      testID={`mobile-session-menu-${session().id}`}
                      accessibilityLabel={t("mobile.chats.manage_session")}
                      class="h-8 w-8 shrink-0 items-center justify-center rounded-full"
                      onPress={() => openManageSheet(session())}
                    >
                      <Icon name="ellipsis" size={15} color={token("muted-foreground")} />
                    </Button>
                  </View>
                );
              }}
            </If>
          </View>
        )}
      </List>

      {/* Session Management Action Sheet (Pin / Rename / Regenerate Title / Archive / Delete) */}
      <Sheet
        open={managedSession() !== null}
        onOpenChange={({ open }) => {
          if (!open) closeManageSheet();
        }}
        side="bottom"
        closeOnSwipe
        grabber
        grabberClass="mx-auto my-2 h-1 w-10 rounded-full bg-border"
        backdropClass="bg-black/50"
        popupClass="rounded-t-2xl border-t border-border bg-popover px-5 pb-6 pt-2"
        accessibilityLabel={t("mobile.chats.manage_session")}
      >
        <View testID="mobile-session-actions-sheet" class="gap-3 pb-2">
          <If when={managedSession() !== null}>
            {() => {
              const session = () => managedSession()!;
              return (
                <View class="gap-3">
                <View class="flex-row items-center justify-between gap-2">
                  <View class="min-w-0 flex-1">
                    <Text style={{ numberOfLines: 1 }} class="text-base font-semibold text-foreground">
                      {session().title || t("store.new_task")}
                    </Text>
                    <Text style={{ numberOfLines: 1 }} class="text-xs text-muted-foreground">
                      {session().global ? t("mobile.chats.global_sessions") : workspaceName(sessionWorkspacePath(session()))}
                    </Text>
                  </View>
                  <Button
                    testID="mobile-session-actions-close"
                    accessibilityLabel={t("mobile.chat.close")}
                    class="h-8 w-8 shrink-0 items-center justify-center rounded-full bg-muted"
                    onPress={closeManageSheet}
                  >
                    <Icon name="x" size={14} color={token("foreground")} />
                  </Button>
                </View>

                {/* Inline Rename Editor */}
                <If when={renaming()}>
                  <View class="gap-2.5">
                    <Input
                      testID="mobile-session-rename-input"
                      value={renameDraft()}
                      placeholder={t("mobile.chats.rename_placeholder")}
                      onChange={({ value }) => renameDraft.set(value)}
                      class="rounded-xl border border-border bg-background px-3 py-2.5 text-sm text-foreground"
                    />
                    <View class="flex-row justify-end gap-2">
                      <Button
                        class="rounded-xl border border-border px-4 py-2"
                        onPress={() => renaming.set(false)}
                      >
                        <Text class="text-xs text-foreground">{t("mobile.connect.cancel")}</Text>
                      </Button>
                      <Button
                        testID="mobile-session-rename-save"
                        disabled={renameDraft().trim().length === 0}
                        class="rounded-xl bg-primary px-4 py-2 disabled:opacity-40"
                        onPress={() => {
                          const next = renameDraft().trim();
                          if (!next) return;
                          controller.hapticNotify("success");
                          store.renameSession(session().id, next);
                          closeManageSheet();
                        }}
                      >
                        <Text class="text-xs font-medium text-primary-foreground">{t("mobile.chats.save_rename")}</Text>
                      </Button>
                    </View>
                  </View>
                </If>

                {/* Delete Confirmation */}
                <If when={!renaming() && confirmDelete()}>
                  <View class="gap-3 rounded-2xl border border-destructive/40 bg-destructive/5 p-3.5">
                    <Text class="text-sm font-medium text-destructive">{t("mobile.chats.delete_confirm")}</Text>
                    <View class="flex-row justify-end gap-2">
                      <Button
                        class="rounded-xl border border-border bg-background px-4 py-2"
                        onPress={() => confirmDelete.set(false)}
                      >
                        <Text class="text-xs text-foreground">{t("mobile.connect.cancel")}</Text>
                      </Button>
                      <Button
                        testID="mobile-session-delete-confirm"
                        class="rounded-xl bg-destructive px-4 py-2"
                        onPress={() => {
                          controller.hapticNotify("warning");
                          store.deleteSession(session().id);
                          closeManageSheet();
                        }}
                      >
                        <Text class="text-xs font-medium text-white">{t("mobile.chats.delete")}</Text>
                      </Button>
                    </View>
                  </View>
                </If>

                {/* Primary Actions List */}
                <If when={!renaming() && !confirmDelete()}>
                  <View class="gap-1.5">
                    <Button
                      testID="mobile-session-pin"
                      class="flex-row items-center gap-3 rounded-xl border border-border bg-background px-3.5 py-3"
                      onPress={() => {
                        controller.hapticSelect();
                        store.setSessionPinned(session().id, !session().pinned);
                        closeManageSheet();
                      }}
                    >
                      <Icon name={session().pinned ? "pin-off" : "pin"} size={16} color={token("foreground")} />
                      <Text class="text-sm text-foreground">
                        {session().pinned ? t("mobile.chats.unpin") : t("mobile.chats.pin")}
                      </Text>
                    </Button>

                    <Button
                      testID="mobile-session-rename"
                      class="flex-row items-center gap-3 rounded-xl border border-border bg-background px-3.5 py-3"
                      onPress={() => {
                        controller.hapticSelect();
                        renameDraft.set(session().title || "");
                        renaming.set(true);
                      }}
                    >
                      <Icon name="pencil" size={16} color={token("foreground")} />
                      <Text class="text-sm text-foreground">{t("mobile.chats.rename")}</Text>
                    </Button>

                    <Button
                      testID="mobile-session-regen-title"
                      class="flex-row items-center gap-3 rounded-xl border border-border bg-background px-3.5 py-3"
                      onPress={() => {
                        controller.hapticSelect();
                        store.regenerateSessionTitle(session().id);
                        closeManageSheet();
                      }}
                    >
                      <Icon name="sparkles" size={16} color={token("foreground")} />
                      <Text class="text-sm text-foreground">{t("mobile.chats.regenerate_title")}</Text>
                    </Button>

                    <Button
                      testID="mobile-session-archive"
                      class="flex-row items-center gap-3 rounded-xl border border-border bg-background px-3.5 py-3"
                      onPress={() => {
                        controller.hapticSelect();
                        store.setSessionArchived(session().id, !session().archived);
                        closeManageSheet();
                      }}
                    >
                      <Icon name={session().archived ? "archive-restore" : "archive"} size={16} color={token("foreground")} />
                      <Text class="text-sm text-foreground">
                        {session().archived ? t("mobile.chats.unarchive") : t("mobile.chats.archive")}
                      </Text>
                    </Button>

                    <Button
                      testID="mobile-session-delete"
                      class="flex-row items-center gap-3 rounded-xl border border-destructive/40 bg-background px-3.5 py-3"
                      onPress={() => {
                        controller.hapticSelect();
                        confirmDelete.set(true);
                      }}
                    >
                      <Icon name="trash" size={16} color={token("destructive")} />
                      <Text class="text-sm font-medium text-destructive">{t("mobile.chats.delete")}</Text>
                    </Button>
                  </View>
                </If>
              </View>
            );
          }}
        </If>
        </View>
      </Sheet>

      {/* New Chat Sheet */}
      <Sheet
        open={newSheetOpen()}
        onOpenChange={({ open }) => newSheetOpen.set(open)}
        side="bottom"
        closeOnSwipe
        grabber
        grabberClass="mx-auto my-2 h-1 w-10 rounded-full bg-border"
        backdropClass="bg-black/50"
        popupClass="rounded-t-2xl border-t border-border bg-popover pb-6 pt-2"
        accessibilityLabel={t("mobile.chats.new_session")}
      >
        <View class="gap-4">
          <Text class="px-5 text-base font-semibold text-foreground">{t("mobile.chats.new_session")}</Text>
          <View class="gap-2">
            <Text class="px-5 text-xs font-medium text-muted-foreground">{t("mobile.chats.workspace_label")}</Text>
            <Scroll class="max-h-56">
              <View class="gap-1.5 px-5">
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
          <View class="mx-5 flex-row items-center justify-between gap-3 rounded-xl border border-border bg-background px-3.5 py-2.5">
            <View class="min-w-0 flex-1 gap-0.5">
              <Text class="text-xs font-medium text-foreground">{t("mobile.chats.worktree_toggle")}</Text>
              <Text class="text-[11px] text-muted-foreground">{t("mobile.chats.worktree_desc")}</Text>
            </View>
            <Switch
              testID="mobile-new-chat-worktree"
              checked={useWorktree()}
              onChange={({ checked }) => {
                controller.hapticSelect();
                useWorktree.set(checked);
              }}
            />
          </View>
          <View class="px-5">
            <Button
              testID="mobile-confirm-new-chat"
              class="items-center rounded-xl bg-primary py-3"
              onPress={startNewChat}
            >
              <Text class="text-sm font-medium text-primary-foreground">{t("mobile.chats.create_button")}</Text>
            </Button>
          </View>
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
