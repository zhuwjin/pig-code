import { Scroll, Text, View, computed, signal, token } from "nsh";
import { Button, Input, Select, Tooltip } from "nsh/base";
import { t } from "../../i18n";
import type { SessionMeta } from "../../protocol";
import {
  sessionWorkspacePath,
  workspaceIdentityKey,
  workspaceName,
  type UiContext,
} from "../../ui-context";
import { ConfirmDialog } from "../../ui/dialog";
import { POPUP_MOTION_CLASS, popupGlassProps } from "../../ui/glass";
import { Icon } from "../icon";
import { formatSessionTime } from "../sidebar";

type ArchivedScopeFilter = "all" | "projects" | "bots" | `ws:${string}`;

function ActionTooltip(props: { label: string }) {
  return (
    <Tooltip delay={250} class="max-w-72 rounded-md border border-border bg-popover px-2 py-1 shadow-lg">
      <Text class="text-xs text-foreground">{props.label}</Text>
    </Tooltip>
  );
}

export function ArchivedSessionsCard(
  props: UiContext & {
    fullPage?: boolean;
    onCloseSettings?: () => void;
  },
) {
  const { store } = props;
  const query = signal("");
  const scopeFilter = signal<ArchivedScopeFilter>("all");
  const confirmTarget = signal<
    | { kind: "single"; session: SessionMeta }
    | { kind: "bulk"; ids: string[]; count: number }
    | null
  >(null);

  const allArchived = computed(() =>
    store
      .archivedSessions()
      .filter((session) => !session.channel_id)
      .sort((a, b) => b.updated_at - a.updated_at),
  );

  const workspaceFilterOptions = computed(() => {
    const seen = new Map<string, string>();
    for (const session of allArchived()) {
      if (session.bot_id) continue;
      const path = sessionWorkspacePath(session);
      const key = workspaceIdentityKey(path, session.remote_device_id ?? null);
      if (!seen.has(key)) {
        seen.set(key, workspaceName(path));
      }
    }
    return Array.from(seen.entries()).map(([key, name]) => ({
      value: `ws:${key}` as ArchivedScopeFilter,
      title: name,
    }));
  });

  const filterItems = computed(() => [
    { value: "all" as ArchivedScopeFilter, title: t("settings.general.archived.filter_all") },
    { value: "projects" as ArchivedScopeFilter, title: t("settings.general.archived.filter_projects") },
    { value: "bots" as ArchivedScopeFilter, title: t("settings.general.archived.filter_bots") },
    ...workspaceFilterOptions(),
  ]);

  const activeFilterValue = () => {
    const current = scopeFilter();
    return filterItems().some((item) => item.value === current) ? current : "all";
  };

  const activeFilterTitle = () =>
    filterItems().find((item) => item.value === activeFilterValue())?.title
    ?? t("settings.general.archived.filter_all");

  const sessionSourceLabel = (session: SessionMeta): string => {
    if (session.bot_id) {
      return store.botById(session.bot_id)?.name ?? session.bot_id;
    }
    return workspaceName(sessionWorkspacePath(session));
  };

  const filteredSessions = computed(() => {
    const scope = activeFilterValue();
    const needle = query().trim().toLowerCase();
    return allArchived().filter((session) => {
      if (scope === "projects" && session.bot_id) return false;
      if (scope === "bots" && !session.bot_id) return false;
      if (scope.startsWith("ws:")) {
        if (session.bot_id) return false;
        const key = workspaceIdentityKey(
          sessionWorkspacePath(session),
          session.remote_device_id ?? null,
        );
        if (`ws:${key}` !== scope) return false;
      }
      if (!needle) return true;
      const title = (session.title || t("store.new_task")).toLowerCase();
      const source = sessionSourceLabel(session).toLowerCase();
      const rawPath = sessionWorkspacePath(session).toLowerCase();
      return title.includes(needle) || source.includes(needle) || rawPath.includes(needle);
    });
  });

  const openArchivedSession = (session: SessionMeta) => {
    if (session.bot_id) {
      store.setWorkMode("bot");
    } else {
      store.setWorkMode("project");
    }
    store.openSession(session.id);
    props.onCloseSettings?.();
  };

  const restoreAllFiltered = () => {
    for (const session of filteredSessions()) {
      store.setSessionArchived(session.id, false);
    }
  };

  const runConfirmedDelete = () => {
    const target = confirmTarget();
    confirmTarget.set(null);
    if (!target) return;
    if (target.kind === "single") {
      store.deleteSession(target.session.id);
      return;
    }
    for (const id of target.ids) {
      store.deleteSession(id);
    }
  };

  return (
    <View testID="archived-sessions-card" class={props.fullPage ? "gap-4" : "gap-3 p-4"}>
      <View class="flex-row flex-wrap items-center gap-2">
        <View class="h-9 min-w-44 flex-1 flex-row items-center gap-2 rounded-(--radius) border border-border bg-background px-2.5">
          <Icon name="search" size={13} color={token("muted-foreground")} />
          <Input
            testID="archived-sessions-search"
            value={query()}
            placeholder={t("settings.general.archived.search_placeholder")}
            autoCorrect={false}
            onChange={({ value }) => query.set(value)}
            class="min-w-0 flex-1 px-0 py-0 text-xs text-foreground placeholder:text-muted-foreground"
          />
          <If when={query().length > 0}>
            <Button
              testID="archived-sessions-search-clear"
              accessibilityLabel={t("search.clear_label")}
              class="h-5 w-5 shrink-0 items-center justify-center rounded hover:bg-accent"
              onPress={() => query.set("")}
            >
              <Icon name="x" size={11} color={token("muted-foreground")} />
            </Button>
          </If>
        </View>

        <Select
          items={filterItems()}
          value={activeFilterValue()}
          onChange={({ value }) => {
            if (value) scopeFilter.set(value as ArchivedScopeFilter);
          }}
          accessibilityLabel={t("settings.general.archived.filter_label")}
          placement="bottom"
          align="end"
          {...popupGlassProps("menu")}
          popupClass={`max-h-72 w-52 rounded-xl border border-border bg-popover/90 p-1 shadow-xl ${POPUP_MOTION_CLASS}`}
          itemClass="rounded-(--radius) px-2.5 py-1.5 hover:bg-accent selected:bg-accent/60"
          renderItem={(item) => (
            <View testID={`archived-filter-${item.value}`} class="flex-row items-center gap-2">
              <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-foreground">
                {item.title}
              </Text>
              <If when={activeFilterValue() === item.value}>
                <Icon name="check" size={12} color={token("primary")} />
              </If>
            </View>
          )}
          trigger={
            <View
              role="button"
              testID="archived-sessions-filter"
              class="h-9 w-40 cursor-pointer flex-row items-center gap-2 rounded-(--radius) border border-border bg-background px-2.5 hover:bg-accent"
            >
              <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-foreground">
                {activeFilterTitle()}
              </Text>
              <Icon name="chevron-down" size={12} color={token("muted-foreground")} />
            </View>
          }
        />

        <If when={filteredSessions().length > 0}>
          <Button
            testID="archived-sessions-restore-all"
            class="h-9 shrink-0 flex-row items-center justify-center gap-1.5 rounded-(--radius) border border-border bg-background px-2.5 hover:bg-accent"
            onPress={restoreAllFiltered}
          >
            <Icon name="undo-2" size={12} color={token("foreground")} />
            <Text class="text-xs text-foreground">
              {t("settings.general.archived.restore_all")}
            </Text>
          </Button>
          <Button
            testID="archived-sessions-delete-all"
            class="h-9 shrink-0 flex-row items-center justify-center gap-1.5 rounded-(--radius) border border-destructive/40 bg-destructive/10 px-2.5 hover:bg-destructive/20"
            onPress={() => {
              const ids = filteredSessions().map((s) => s.id);
              confirmTarget.set({ kind: "bulk", ids, count: ids.length });
            }}
          >
            <Icon name="trash" size={12} color={token("destructive")} />
            <Text class="text-xs text-destructive">
              {t("settings.general.archived.delete_all")}
            </Text>
          </Button>
        </If>
      </View>

      <If when={allArchived().length === 0}>
        <View
          testID="archived-sessions-empty"
          class="items-center justify-center gap-1.5 rounded-lg border border-dashed border-border/80 px-4 py-7"
        >
          <Icon name="archive" size={18} color={token("muted-foreground")} class="opacity-70" />
          <Text class="text-xs font-medium text-foreground">
            {t("settings.general.archived.empty_title")}
          </Text>
          <Text class="text-center text-[11px] text-muted-foreground">
            {t("settings.general.archived.empty_hint")}
          </Text>
        </View>
      </If>

      <If when={allArchived().length > 0 && filteredSessions().length === 0}>
        <View class="items-center justify-center rounded-lg border border-border/60 px-4 py-6">
          <Text class="text-xs text-muted-foreground">
            {t("settings.general.archived.no_matches")}
          </Text>
        </View>
      </If>

      <If when={filteredSessions().length > 0}>
        <View class="overflow-hidden rounded-xl border border-border">
          <Scroll class={props.fullPage ? "" : "max-h-96"} fadingEdgeLength={{ start: 6, end: 12 }}>
            <View testID="archived-sessions-list">
              <Each of={filteredSessions()} key={(session) => session.id}>
                {(session) => (
                  <View
                    testID={`archived-session-${session().id}`}
                    class="flex-row items-center gap-2.5 border-b border-border/70 px-3 py-2.5 last:border-b-0 hover:bg-accent/40"
                  >
                    <Icon
                      name={session().bot_id ? "bot" : "message-square"}
                      size={14}
                      color={token("muted-foreground")}
                      class="shrink-0"
                    />
                    <Button
                      testID={`archived-session-open-${session().id}`}
                      class="min-w-0 flex-1 items-start gap-0.5"
                      onPress={() => openArchivedSession(session())}
                    >
                      <Text
                        style={{ numberOfLines: 1 }}
                        class="w-full text-left text-xs font-medium text-foreground"
                      >
                        {session().title || t("store.new_task")}
                      </Text>
                      <Text
                        style={{ numberOfLines: 1 }}
                        class="w-full text-left text-[11px] text-muted-foreground"
                      >
                        {`${sessionSourceLabel(session())} · ${formatSessionTime(session().updated_at)}`}
                      </Text>
                    </Button>
                    <View class="shrink-0 flex-row items-center gap-1">
                      <Button
                        testID={`session-unarchive-${session().id}`}
                        accessibilityLabel={t("settings.general.archived.restore")}
                        tooltip={<ActionTooltip label={t("settings.general.archived.restore")} />}
                        class="h-7 shrink-0 flex-row items-center justify-center gap-1 rounded-(--radius) border border-border bg-background px-2 hover:bg-accent"
                        onPress={() => store.setSessionArchived(session().id, false)}
                      >
                        <Icon name="undo-2" size={11} color={token("primary")} />
                        <Text class="text-[11px] font-medium text-primary">
                          {t("settings.general.archived.restore")}
                        </Text>
                      </Button>
                      <Button
                        testID={`archived-session-delete-${session().id}`}
                        accessibilityLabel={t("settings.general.archived.delete")}
                        tooltip={<ActionTooltip label={t("settings.general.archived.delete")} />}
                        class="h-7 w-7 shrink-0 items-center justify-center rounded-(--radius) border border-transparent hover:border-destructive/30 hover:bg-destructive/10"
                        onPress={() => confirmTarget.set({ kind: "single", session: session() })}
                      >
                        <Icon name="trash" size={12} color={token("destructive")} />
                      </Button>
                    </View>
                  </View>
                )}
              </Each>
            </View>
          </Scroll>
        </View>
      </If>

      <If when={confirmTarget() !== null}>
        <ConfirmDialog
          testID="archived-sessions-delete-confirm"
          title={
            confirmTarget()!.kind === "bulk"
              ? t("settings.general.archived.confirm_delete_all_title", {
                  count: String((confirmTarget() as { kind: "bulk"; count: number }).count),
                })
              : t("settings.general.archived.confirm_delete_one_title")
          }
          description={
            confirmTarget()!.kind === "bulk"
              ? t("settings.general.archived.confirm_delete_all_description", {
                  count: String((confirmTarget() as { kind: "bulk"; count: number }).count),
                })
              : t("settings.general.archived.confirm_delete_one_description", {
                  title:
                    (confirmTarget() as { kind: "single"; session: SessionMeta }).session.title
                    || t("store.new_task"),
                })
          }
          confirmLabel={t("settings.general.archived.delete")}
          cancelLabel={t("common.cancel")}
          onConfirm={runConfirmedDelete}
          onCancel={() => confirmTarget.set(null)}
        />
      </If>
    </View>
  );
}
