import { Scroll, Text, View, effect, signal, token } from "nsh";
import { Button, Switch } from "nsh/base";
import { formatClock } from "../conversation";
import { t } from "../i18n";
import type { Routine } from "../protocol";
import type { UiContext } from "../ui-context";
import { Icon } from "./icon";
import {
  RoutineEditorDialog,
  WebhookCopyMenu,
  formatNextRunLabel,
  formatRoutineDurationMs,
  routineStatusColor,
  routineStatusLabelKey,
  scheduleSummary,
} from "./routines-panel";
import { Segmented } from "./segmented";

type CenterTab = "list" | "runs";
type ScopeFilter = "all" | "project" | "bot" | "team";
type StatusFilter = "all" | "enabled" | "paused" | "failed" | "webhook";

function shortPathName(path: string | null | undefined): string {
  if (!path) return "";
  const trimmed = path.replace(/[\\/]+$/, "");
  const parts = trimmed.split(/[\\/]/);
  return parts[parts.length - 1] || trimmed;
}

export function RoutinesWorkspace(props: UiContext) {
  const { store } = props;
  const tab = signal<CenterTab>("list");
  const scopeFilter = signal<ScopeFilter>("all");
  const statusFilter = signal<StatusFilter>("all");
  const editorOpen = signal(false);
  const editingRoutine = signal<Routine | null>(null);
  const expandedRuns = signal<Record<string, boolean>>({});
  const runError = signal("");

  effect(() => {
    queueMicrotask(() => {
      void store.loadAllRoutines();
      void store.loadRecentRoutineRuns();
    });
  });

  const allRoutines = () => store.allRoutines();
  const recentRuns = () => store.recentRoutineRuns();

  const activeCount = () => allRoutines().filter((r) => r.enabled).length;
  const failedCount = () =>
    allRoutines().filter((r) => r.last_status === "failed" || r.last_status === "timed_out").length;

  const filteredRoutines = () => {
    const sf = scopeFilter();
    const st = statusFilter();
    return allRoutines().filter((r) => {
      if (sf === "team" && !r.team_channel_id) return false;
      if (sf === "bot" && (!r.bot_id || Boolean(r.team_channel_id))) return false;
      if (sf === "project" && (Boolean(r.bot_id) || Boolean(r.team_channel_id))) return false;

      if (st === "enabled" && !r.enabled) return false;
      if (st === "paused" && r.enabled) return false;
      if (st === "failed" && r.last_status !== "failed" && r.last_status !== "timed_out") return false;
      if (st === "webhook" && r.schedule.kind !== "webhook") return false;
      return true;
    });
  };

  const routineScopeBadge = (routine: Routine): { icon: "hash" | "bot" | "folder"; label: string } => {
    if (routine.team_channel_id) {
      const ch = store.teamChannels().find((c) => c.channel_id === routine.team_channel_id);
      return {
        icon: "hash",
        label: t("routines.workspace.scope_team", { name: ch?.name ?? routine.team_channel_id }),
      };
    }
    if (routine.bot_id) {
      const bot = store.botById(routine.bot_id);
      return {
        icon: "bot",
        label: t("routines.workspace.scope_bot", { name: bot?.name ?? routine.bot_id }),
      };
    }
    return {
      icon: "folder",
      label: t("routines.workspace.scope_project", { name: shortPathName(routine.cwd) || "Workspace" }),
    };
  };

  const routineNameById = (routineId: string): string => {
    return allRoutines().find((r) => r.routine_id === routineId)?.name ?? t("routines.workspace.unknown_routine");
  };

  const toggleHistory = (routineId: string) => {
    const next = !(expandedRuns()[routineId] ?? false);
    expandedRuns.update((all) => ({ ...all, [routineId]: next }));
    if (next) {
      store.markRoutineRead(routineId);
      void store.loadRoutineRuns(routineId);
    }
  };

  const triggerRunNow = async (routineId: string) => {
    runError.set("");
    store.markRoutineRead(routineId);
    expandedRuns.update((all) => ({ ...all, [routineId]: true }));
    try {
      await store.runRoutineNow(routineId);
    } catch (error) {
      runError.set(error instanceof Error ? error.message : String(error));
    }
  };

  return (
    <View testID="routines-workspace" class="min-h-0 flex-1 bg-background">
      {/* Header */}
      <View class="shrink-0 gap-3 border-b border-border px-6 py-4">
        <View class="flex-row flex-wrap items-center justify-between gap-3">
          <View class="min-w-0 flex-1 gap-0.5">
            <View class="flex-row flex-wrap items-center gap-2">
              <Icon name="clock" size={16} color={token("primary")} />
              <Text class="text-base font-semibold text-foreground">{t("routines.workspace.title")}</Text>
              <Text class="rounded-full bg-primary/10 px-2 py-0.5 font-mono text-[11px] font-medium text-primary">
                {t("routines.workspace.stat_enabled", { count: activeCount() })}
              </Text>
              <Text class="rounded-full bg-muted px-2 py-0.5 font-mono text-[11px] text-muted-foreground">
                {t("routines.workspace.stat_total", { count: allRoutines().length })}
              </Text>
              <If when={failedCount() > 0}>
                <Text class="rounded-full bg-destructive/10 px-2 py-0.5 font-mono text-[11px] font-medium text-destructive">
                  {t("routines.workspace.stat_failed", { count: failedCount() })}
                </Text>
              </If>
            </View>
            <Text class="text-xs text-muted-foreground">{t("routines.workspace.subtitle")}</Text>
          </View>

          <View class="flex-row items-center gap-2">
            <Segmented
              testID="routines-center-tabs"
              value={tab()}
              onChange={(next) => {
                tab.set(next);
                if (next === "runs") void store.loadRecentRoutineRuns();
              }}
              options={[
                { value: "list", label: t("routines.workspace.tab_list") },
                { value: "runs", label: t("routines.workspace.tab_runs") },
              ]}
            />
            <Button
              testID="routines-center-refresh"
              accessibilityLabel={t("routines.refresh")}
              class="h-8 w-8 items-center justify-center rounded-(--radius) border border-border hover:bg-accent"
              onPress={() => {
                void store.loadAllRoutines();
                void store.loadRecentRoutineRuns();
              }}
            >
              <Icon name="refresh-cw" size={13} color={token("muted-foreground")} />
            </Button>
            <Button
              testID="routines-center-create"
              class="flex-row items-center gap-1.5 rounded-(--radius) bg-primary px-3 py-1.5 hover:opacity-90"
              onPress={() => {
                editingRoutine.set(null);
                editorOpen.set(true);
              }}
            >
              <Icon name="plus" size={13} color={token("primary-foreground")} />
              <Text class="text-xs font-medium text-primary-foreground">{t("routines.create_title")}</Text>
            </Button>
          </View>
        </View>

        <If when={tab() === "list"}>
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <View class="flex-row flex-wrap items-center gap-1.5">
              {(["all", "project", "bot", "team"] as ScopeFilter[]).map((key) => {
                const active = () => scopeFilter() === key;
                const labelKey = key === "all"
                  ? "routines.workspace.filter_all"
                  : key === "project"
                    ? "routines.workspace.filter_project"
                    : key === "bot"
                      ? "routines.workspace.filter_bot"
                      : "routines.workspace.filter_team";
                return (
                  <Button
                    testID={`routines-scope-filter-${key}`}
                    selected={active()}
                    class={`rounded-full border px-2.5 py-1 ${active() ? "border-primary bg-primary/10" : "border-border bg-background hover:bg-muted"}`}
                    onPress={() => scopeFilter.set(key)}
                  >
                    <Text class={`text-xs ${active() ? "text-primary" : "text-muted-foreground"}`}>
                      {t(labelKey)}
                    </Text>
                  </Button>
                );
              })}
            </View>
            <View class="flex-row flex-wrap items-center gap-1.5">
              {(["all", "enabled", "paused", "failed", "webhook"] as StatusFilter[]).map((key) => {
                const active = () => statusFilter() === key;
                const labelKey = key === "all"
                  ? "routines.workspace.status_all"
                  : key === "enabled"
                    ? "routines.workspace.status_enabled"
                    : key === "paused"
                      ? "routines.workspace.status_paused"
                      : key === "failed"
                        ? "routines.workspace.status_failed"
                        : "routines.workspace.status_webhook";
                return (
                  <Button
                    testID={`routines-status-filter-${key}`}
                    selected={active()}
                    class={`rounded-full border px-2.5 py-1 ${active() ? "border-primary/60 bg-accent" : "border-border/70 bg-background hover:bg-muted"}`}
                    onPress={() => statusFilter.set(key)}
                  >
                    <Text class={`text-xs ${active() ? "text-foreground" : "text-muted-foreground"}`}>
                      {t(labelKey)}
                    </Text>
                  </Button>
                );
              })}
            </View>
          </View>
        </If>
      </View>

      {/* Main Content */}
      <Scroll class="min-h-0 flex-1" contentClass="mx-auto w-full max-w-5xl gap-3 px-6 py-5">
        <If when={runError().length > 0}>
          <Text testID="routines-center-error" class="rounded-lg bg-destructive/10 px-3 py-2 text-xs text-destructive">
            {runError()}
          </Text>
        </If>

        <If when={tab() === "list"}>
          <If when={filteredRoutines().length === 0}>
            <View testID="routines-center-empty" class="items-center justify-center gap-2 rounded-xl border border-dashed border-border py-14">
              <Icon name="clock" size={24} color={token("muted-foreground")} />
              <Text class="text-sm text-muted-foreground">
                {t(allRoutines().length === 0 ? "routines.empty" : "routines.workspace.empty_filtered")}
              </Text>
            </View>
          </If>

          <Each of={filteredRoutines()} key={(r) => r.routine_id}>
            {(routine) => {
              const isRunning = () => store.routineRunning()[routine().routine_id] ?? false;
              const hasUnread = () => Boolean(store.unreadRoutines()[routine().routine_id]);
              const runs = () => store.routineRuns()[routine().routine_id] ?? [];
              const showRuns = () => expandedRuns()[routine().routine_id] ?? false;
              const badge = () => routineScopeBadge(routine());
              const nextRun = () => formatNextRunLabel(routine());
              const hasPrecheck = () => Boolean(routine().precheck_command?.trim());
              const modelChip = () => {
                const mid = routine().model_id;
                const rl = routine().reasoning_level;
                if (!mid && !rl) return null;
                if (mid && rl) return `${mid} (${rl})`;
                return mid || rl;
              };
              return (
                <View
                  testID={`routines-center-card-${routine().routine_id}`}
                  class="gap-2.5 rounded-xl border border-border bg-card/40 p-4"
                >
                  <View class="flex-row items-start justify-between gap-3">
                    <View class="min-w-0 flex-1 gap-1">
                      <View class="flex-row flex-wrap items-center gap-2">
                        <If when={hasUnread()}>
                          <View class="h-2 w-2 shrink-0 rounded-full" style={{ backgroundColor: token("primary") }} />
                        </If>
                        <Text class="text-sm font-semibold text-foreground">{routine().name}</Text>
                        <View class="flex-row items-center gap-1 rounded-full border border-border/80 bg-muted/60 px-2 py-0.5">
                          <Icon name={badge().icon} size={10} color={token("muted-foreground")} />
                          <Text class="text-[11px] text-muted-foreground">{badge().label}</Text>
                        </View>
                        <If when={routine().last_status != null}>
                          <Text
                            class="rounded px-1.5 py-0.5 text-[10px] font-medium"
                            style={{
                              color: routineStatusColor(routine().last_status!),
                              backgroundColor: token("muted"),
                            }}
                          >
                            {t(routineStatusLabelKey(routine().last_status!))}
                          </Text>
                        </If>
                      </View>
                      <View class="flex-row flex-wrap items-center gap-2">
                        <Text class="font-mono text-xs text-muted-foreground">
                          {scheduleSummary(routine().schedule)}
                        </Text>
                        <If when={Boolean(nextRun())}>
                          <Text class="rounded bg-muted/60 px-1.5 py-0.5 font-mono text-[11px] text-muted-foreground">
                            {nextRun()}
                          </Text>
                        </If>
                        <If when={hasPrecheck()}>
                          <View class="flex-row items-center gap-1 rounded bg-muted/70 px-1.5 py-0.5">
                            <Icon name="terminal" size={10} color={token("muted-foreground")} />
                            <Text class="text-[11px] text-muted-foreground">{t("routines.badge.precheck")}</Text>
                          </View>
                        </If>
                        <If when={Boolean(modelChip())}>
                          <View class="flex-row items-center gap-1 rounded bg-muted/70 px-1.5 py-0.5">
                            <Icon name="cpu" size={10} color={token("muted-foreground")} />
                            <Text class="font-mono text-[11px] text-muted-foreground">{modelChip()}</Text>
                          </View>
                        </If>
                      </View>
                    </View>

                    <Switch
                      testID={`routines-center-toggle-${routine().routine_id}`}
                      checked={routine().enabled}
                      accessibilityLabel={routine().name}
                      onChange={({ checked }) => void store.toggleRoutine(routine().routine_id, checked)}
                      trackClass="h-5 w-9 shrink-0 rounded-full bg-muted p-0.5 transition-colors checked:bg-primary"
                      thumbClass="h-4 w-4 rounded-full bg-background shadow-sm transition-transform checked:translate-x-4"
                    />
                  </View>

                  <Text style={{ numberOfLines: 2 }} class="text-xs leading-5 text-muted-foreground">
                    {routine().prompt}
                  </Text>

                  <View class="flex-row flex-wrap items-center gap-2 pt-0.5">
                    <Button
                      testID={`routines-center-run-${routine().routine_id}`}
                      disabled={isRunning()}
                      class="flex-row items-center gap-1 rounded-(--radius) border border-border px-2.5 py-1 hover:bg-accent disabled:opacity-40"
                      onPress={() => void triggerRunNow(routine().routine_id)}
                    >
                      <Icon name={isRunning() ? "loader-circle" : "play"} size={11} color={token("foreground")} />
                      <Text class="text-xs text-foreground">
                        {t(isRunning() ? "routines.running" : "routines.run_now")}
                      </Text>
                    </Button>
                    <If when={routine().schedule.kind === "webhook"}>
                      <WebhookCopyMenu {...props} routine={routine()} />
                    </If>
                    <Button
                      testID={`routines-center-history-${routine().routine_id}`}
                      class="rounded-(--radius) border border-border px-2.5 py-1 hover:bg-accent"
                      onPress={() => toggleHistory(routine().routine_id)}
                    >
                      <Text class="text-xs text-foreground">{t("routines.history")}</Text>
                    </Button>
                    <Button
                      testID={`routines-center-edit-${routine().routine_id}`}
                      class="rounded-(--radius) border border-border px-2.5 py-1 hover:bg-accent"
                      onPress={() => {
                        editingRoutine.set(routine());
                        editorOpen.set(true);
                      }}
                    >
                      <Text class="text-xs text-foreground">{t("common.edit")}</Text>
                    </Button>
                    <Button
                      testID={`routines-center-delete-${routine().routine_id}`}
                      class="rounded-(--radius) border border-destructive/40 px-2.5 py-1 hover:bg-destructive/10"
                      onPress={() => void store.deleteRoutine(routine().routine_id)}
                    >
                      <Text class="text-xs text-destructive">{t("common.delete")}</Text>
                    </Button>
                  </View>

                  <If when={showRuns()}>
                    <View class="gap-1.5 border-t border-border pt-2.5">
                      <If when={runs().length === 0}>
                        <Text class="text-xs text-muted-foreground">{t("routines.no_runs")}</Text>
                      </If>
                      <Each of={runs()} key={(run) => run.run_id}>
                        {(run) => (
                          <View class="gap-1 rounded-lg bg-muted/40 px-3 py-2">
                            <View class="flex-row items-center justify-between gap-2">
                              <View class="flex-row items-center gap-2">
                                <Text
                                  class="text-xs font-medium"
                                  style={{ color: routineStatusColor(run().status) }}
                                >
                                  {t(routineStatusLabelKey(run().status))} · {run().trigger}
                                </Text>
                                <If when={Boolean(run().delivered_message_id)}>
                                  <Text class="rounded bg-primary/10 px-1.5 py-0.5 text-[10px] text-primary">
                                    {t("routines.delivered")}
                                  </Text>
                                </If>
                              </View>
                              <Text class="font-mono text-[11px] text-muted-foreground">
                                {formatClock(run().started_at_ms)} · {formatRoutineDurationMs(run())}
                              </Text>
                            </View>
                            <If when={run().summary.length > 0}>
                              <Text style={{ numberOfLines: 3 }} class="text-xs text-foreground">
                                {run().summary}
                              </Text>
                            </If>
                            <If when={Boolean(run().error)}>
                              <Text style={{ numberOfLines: 2 }} class="text-xs text-destructive">
                                {run().error}
                              </Text>
                            </If>
                          </View>
                        )}
                      </Each>
                    </View>
                  </If>
                </View>
              );
            }}
          </Each>
        </If>

        <If when={tab() === "runs"}>
          <If when={recentRuns().length === 0}>
            <View testID="routines-runs-empty" class="items-center justify-center gap-2 rounded-xl border border-dashed border-border py-14">
              <Icon name="activity" size={24} color={token("muted-foreground")} />
              <Text class="text-sm text-muted-foreground">{t("routines.workspace.runs_empty")}</Text>
            </View>
          </If>

          <Each of={recentRuns()} key={(run) => run.run_id}>
            {(run) => (
              <View
                testID={`routines-timeline-run-${run().run_id}`}
                class="gap-1.5 rounded-xl border border-border bg-card/40 px-4 py-3"
              >
                <View class="flex-row flex-wrap items-center justify-between gap-2">
                  <View class="flex-row flex-wrap items-center gap-2">
                    <Text class="text-sm font-medium text-foreground">
                      {routineNameById(run().routine_id)}
                    </Text>
                    <Text
                      class="rounded bg-muted px-1.5 py-0.5 text-[11px] font-medium"
                      style={{ color: routineStatusColor(run().status) }}
                    >
                      {t(routineStatusLabelKey(run().status))}
                    </Text>
                    <Text class="font-mono text-[11px] text-muted-foreground">{run().trigger}</Text>
                    <If when={Boolean(run().delivered_message_id)}>
                      <Text class="rounded bg-primary/10 px-1.5 py-0.5 text-[10px] text-primary">
                        {t("routines.delivered")}
                      </Text>
                    </If>
                  </View>
                  <Text class="font-mono text-[11px] text-muted-foreground">
                    {formatClock(run().started_at_ms)} · {formatRoutineDurationMs(run())}
                  </Text>
                </View>
                <If when={run().summary.length > 0}>
                  <Text style={{ numberOfLines: 4 }} class="text-xs leading-5 text-foreground">
                    {run().summary}
                  </Text>
                </If>
                <If when={Boolean(run().error)}>
                  <Text style={{ numberOfLines: 3 }} class="text-xs text-destructive">
                    {run().error}
                  </Text>
                </If>
              </View>
            )}
          </Each>
        </If>
      </Scroll>

      <RoutineEditorDialog
        {...props}
        open={editorOpen()}
        editingRoutine={editingRoutine()}
        onClose={() => editorOpen.set(false)}
      />
    </View>
  );
}
