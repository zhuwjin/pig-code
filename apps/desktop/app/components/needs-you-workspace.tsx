import { Scroll, signal, Text, token, View } from "nsh";
import { Button } from "nsh/base";
import { t } from "../i18n";
import type { MessageKey } from "../i18n";
import { formatApprovalDangerWarning, type NeedsYouItem } from "../store";
import type { UiContext } from "../ui-context";
import { workspaceName } from "../ui-context";
import { Icon } from "./icon";
import { QuestionCard } from "./question-card";
import { taskRefLabel, taskStatusClass, taskStatusLabelKey } from "./task-dialog";

type InboxFilter = "all" | "approval" | "question" | "task" | "routine";

const INBOX_FILTERS: { id: InboxFilter; labelKey: MessageKey }[] = [
  { id: "all", labelKey: "needs_you.filter.all" },
  { id: "approval", labelKey: "needs_you.filter.approvals" },
  { id: "question", labelKey: "needs_you.filter.questions" },
  { id: "task", labelKey: "needs_you.filter.tasks" },
  { id: "routine", labelKey: "needs_you.filter.routines" },
];

export function NeedsYouWorkspace(props: UiContext) {
  const { store } = props;
  const filter = signal<InboxFilter>("all");

  const allItems = () => store.needsYouItems();
  const countFor = (kind: InboxFilter) =>
    kind === "all" ? allItems().length : allItems().filter((item) => item.kind === kind).length;
  const visibleItems = () => {
    const active = filter();
    return active === "all" ? allItems() : allItems().filter((item) => item.kind === active);
  };

  const openSessionTarget = (sessionId: string, channelId: string | null) => {
    if (channelId?.startsWith("__expert__:")) {
      store.openSession(channelId.slice("__expert__:".length));
    } else if (channelId) {
      void store.openTeamChannel(channelId);
    } else {
      store.openSession(sessionId);
    }
  };

  const renderItem = (item: () => NeedsYouItem) => {
    const current = item();
    if (current.kind === "approval") {
      const approval = current.approval;
      const isEgress = approval.tool === "NetworkEgress";
      const isPlan = approval.tool === "ExitPlanMode";
      const offersSession = approval.availableDecisions.includes("ApprovedForSession");
      const dangerWarning = formatApprovalDangerWarning(approval.dangerKey);
      return (
        <View
          testID={`inbox-card-${current.id}`}
          class="gap-3 rounded-xl border-2 border-warning/50 bg-card p-4"
        >
          <View class="flex-row items-center gap-2">
            <View class="h-2 w-2 rounded-full bg-warning" />
            <Text class="text-xs font-semibold text-warning">
              {isEgress
                ? t("needs_you.kind.network_egress")
                : isPlan
                  ? t("needs_you.kind.plan")
                  : t("needs_you.kind.approval")}
            </Text>
            <Text class="text-xs text-muted-foreground">·</Text>
            <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs font-medium text-foreground">
              {current.botName ? `${current.botName} · ${current.sessionTitle}` : current.sessionTitle}
            </Text>
            <If when={Boolean(current.cwd)}>
              <Text class="rounded bg-muted px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground">
                {workspaceName(current.cwd!)}
              </Text>
            </If>
          </View>
          <If when={Boolean(current.dispatchProvenance)}>
            <Button
              testID={`inbox-provenance-${current.id}`}
              class="flex-row flex-wrap items-center gap-1.5 rounded-(--radius) bg-muted/60 px-2.5 py-1.5 hover:bg-accent"
              onPress={() => store.openSession(current.dispatchProvenance!.origin_session_id)}
            >
              <Icon name="waypoints" size={12} color={token("primary")} />
              <Text class="text-xs font-medium text-foreground">
                {t("needs_you.dispatched_by", {
                  bot:
                    current.dispatchProvenance!.origin_bot_name
                    ?? current.dispatchProvenance!.origin_bot_id
                    ?? t("notifications.default_session_name"),
                })}
              </Text>
              <If when={Boolean(current.dispatchProvenance!.task_summary)}>
                <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-left text-xs text-muted-foreground">
                  {`· ${current.dispatchProvenance!.task_summary}`}
                </Text>
              </If>
            </Button>
          </If>
          <Text class="text-sm font-medium text-foreground">
            {isPlan
              ? t("approval.plan_prompt")
              : isEgress
                ? t("approval.network_egress_prompt")
                : t("approval.tool_prompt", { tool: approval.tool })}
          </Text>
          <View class="rounded-(--radius) bg-background p-2.5">
            <Text style={{ numberOfLines: 4, userSelect: "text" }} class="font-mono text-xs leading-5 text-foreground">
              {approval.tool === "ExecCommand" ? `$ ${approval.detail}` : approval.detail}
            </Text>
          </View>
          <If when={Boolean(dangerWarning)}>
            <View
              testID={`inbox-danger-${approval.requestId}`}
              class="rounded-(--radius) border border-destructive/40 bg-destructive/10 px-2.5 py-1.5"
            >
              <Text class="text-xs font-medium text-destructive">{dangerWarning!}</Text>
            </View>
          </If>
          <If when={approval.requestedWriteRoots.length > 0}>
            <View testID={`inbox-write-roots-${approval.requestId}`} class="gap-1">
              <Text class="text-xs font-medium text-foreground">{t("approval.write_dirs")}</Text>
              <Each of={approval.requestedWriteRoots} key={(root) => root}>
                {(root) => (
                  <Text style={{ userSelect: "text" }} class="font-mono text-xs text-muted-foreground">
                    {root()}
                  </Text>
                )}
              </Each>
            </View>
          </If>
          <View class="flex-row flex-wrap items-center justify-end gap-2">
            <Button
              testID={`inbox-open-${current.id}`}
              class="rounded-(--radius) border border-border px-2.5 py-1.5 hover:bg-accent"
              onPress={() => openSessionTarget(current.sessionId, current.channelId)}
            >
              <Text class="text-xs text-foreground">{t("needs_you.action.open_session")}</Text>
            </Button>
            <If when={offersSession}>
              <Button
                testID={`inbox-approve-session-${approval.requestId}`}
                class="rounded-(--radius) border border-border px-2.5 py-1.5 hover:bg-accent"
                onPress={() => store.answerApprovalForSession(current.sessionId, "ApprovedForSession", undefined, approval.requestId)}
              >
                <Text class="text-xs text-foreground">
                  {t(isEgress ? "approval.allow_domain_session" : "approval.allow_session")}
                </Text>
              </Button>
            </If>
            <Button
              testID={`inbox-deny-${approval.requestId}`}
              class="rounded-(--radius) border border-border px-2.5 py-1.5 hover:bg-destructive/10"
              onPress={() => store.answerApprovalForSession(current.sessionId, "Reject", undefined, approval.requestId)}
            >
              <Text class="text-xs text-destructive">{t("approval.deny")}</Text>
            </Button>
            <Button
              testID={`inbox-approve-${approval.requestId}`}
              class="rounded-(--radius) bg-primary px-3 py-1.5"
              onPress={() => store.answerApprovalForSession(current.sessionId, "Allow", undefined, approval.requestId)}
            >
              <Text class="text-xs font-medium text-primary-foreground">
                {t(isPlan ? "approval.approve_plan" : "approval.allow")}
              </Text>
            </Button>
          </View>
        </View>
      );
    }

    if (current.kind === "question") {
      return (
        <View
          testID={`inbox-card-${current.id}`}
          class="gap-2.5 rounded-xl border border-info/50 bg-card p-4"
        >
          <View class="flex-row items-center gap-2">
            <Icon name="message-square" size={13} color={token("info")} />
            <Text class="text-xs font-semibold text-info">{t("needs_you.kind.question")}</Text>
            <Text class="text-xs text-muted-foreground">·</Text>
            <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs font-medium text-foreground">
              {current.botName ? `${current.botName} · ${current.sessionTitle}` : current.sessionTitle}
            </Text>
          </View>
          <If when={Boolean(current.dispatchProvenance)}>
            <Button
              testID={`inbox-provenance-${current.id}`}
              class="flex-row flex-wrap items-center gap-1.5 rounded-(--radius) bg-muted/60 px-2.5 py-1.5 hover:bg-accent"
              onPress={() => store.openSession(current.dispatchProvenance!.origin_session_id)}
            >
              <Icon name="waypoints" size={12} color={token("primary")} />
              <Text class="text-xs font-medium text-foreground">
                {t("needs_you.dispatched_by", {
                  bot:
                    current.dispatchProvenance!.origin_bot_name
                    ?? current.dispatchProvenance!.origin_bot_id
                    ?? t("notifications.default_session_name"),
                })}
              </Text>
              <If when={Boolean(current.question.escalatedReason || current.dispatchProvenance!.task_summary)}>
                <Text style={{ numberOfLines: 2 }} class="min-w-0 flex-1 text-left text-xs text-muted-foreground">
                  {`· ${current.question.escalatedReason ?? current.dispatchProvenance!.task_summary}`}
                </Text>
              </If>
            </Button>
          </If>
          <QuestionCard
            {...props}
            question={current.question}
            sessionId={current.sessionId}
            botName={current.botName ?? undefined}
          />
          <View class="flex-row items-center justify-end gap-2">
            <Button
              testID={`inbox-open-${current.id}`}
              class="rounded-(--radius) border border-border px-2.5 py-1.5 hover:bg-accent"
              onPress={() => openSessionTarget(current.sessionId, current.channelId)}
            >
              <Text class="text-xs text-foreground">{t("needs_you.action.open_session")}</Text>
            </Button>
          </View>
        </View>
      );
    }

    if (current.kind === "task") {
      const task = current.task;
      return (
        <View
          testID={`inbox-card-${current.id}`}
          class="gap-2.5 rounded-xl border border-border bg-card p-4"
        >
          <View class="flex-row items-center gap-2">
            <Icon name="list-checks" size={13} color={token(task.status === "blocked" ? "destructive" : "warning")} />
            <Text class="rounded bg-muted px-1.5 py-0.5 font-mono text-[10px] font-semibold text-primary">
              {taskRefLabel(task)}
            </Text>
            <Text class={`rounded-full px-2 py-0.5 text-[10px] font-medium ${taskStatusClass(task.status)}`}>
              {t(taskStatusLabelKey(task.status))}
            </Text>
            <If when={Boolean(task.workspace_cwd)}>
              <Text class="rounded bg-muted px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground">
                {workspaceName(task.workspace_cwd!)}
              </Text>
            </If>
            <If when={Boolean(current.channelName)}>
              <Text class="text-xs text-muted-foreground">#{current.channelName}</Text>
            </If>
          </View>
          <Text class="text-sm font-medium text-foreground">{task.title}</Text>
          <If when={Boolean(task.result_summary?.trim())}>
            <Text style={{ numberOfLines: 2 }} class="text-xs leading-5 text-muted-foreground">
              {task.result_summary}
            </Text>
          </If>
          <View class="flex-row items-center justify-end gap-2">
            <If when={Boolean(task.active_session_id)}>
              <Button
                testID={`inbox-diff-${task.task_id}`}
                class="rounded-(--radius) border border-border px-2.5 py-1.5 hover:bg-accent"
                onPress={() => store.openTaskDiffReview(task)}
              >
                <Text class="text-xs text-foreground">{t("needs_you.action.open_diff")}</Text>
              </Button>
            </If>
            <Button
              testID={`inbox-open-${current.id}`}
              class="rounded-(--radius) bg-primary px-3 py-1.5"
              onPress={() => void store.openTasksWorkspace("all", task.task_id)}
            >
              <Text class="text-xs font-medium text-primary-foreground">{t("needs_you.action.review_task")}</Text>
            </Button>
          </View>
        </View>
      );
    }

    const alert = current.alert;
    const isErr = alert.status === "failed" || alert.status === "timed_out";
    return (
      <View
        testID={`inbox-card-${current.id}`}
        class="gap-2.5 rounded-xl border border-border bg-card p-4"
      >
        <View class="flex-row items-center gap-2">
          <Icon name="clock" size={13} color={token(isErr ? "destructive" : "primary")} />
          <Text class={isErr ? "text-xs font-semibold text-destructive" : "text-xs font-semibold text-primary"}>
            {t("needs_you.kind.routine")}
          </Text>
          <Text class="text-xs text-muted-foreground">·</Text>
          <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm font-medium text-foreground">
            {alert.routineName}
          </Text>
          <Text class="rounded-full bg-muted px-2 py-0.5 font-mono text-[10px] text-muted-foreground">
            {alert.status}
          </Text>
        </View>
        <View class="flex-row items-center justify-end gap-2">
          <Button
            testID={`inbox-dismiss-${alert.routineId}`}
            class="rounded-(--radius) border border-border px-2.5 py-1.5 hover:bg-accent"
            onPress={() => store.markRoutineRead(alert.routineId)}
          >
            <Text class="text-xs text-foreground">{t("needs_you.action.dismiss")}</Text>
          </Button>
          <Button
            testID={`inbox-open-${current.id}`}
            class="rounded-(--radius) bg-primary px-3 py-1.5"
            onPress={() => store.openNeedsYouRoutine(alert)}
          >
            <Text class="text-xs font-medium text-primary-foreground">{t("needs_you.action.open_routine")}</Text>
          </Button>
        </View>
      </View>
    );
  };

  return (
    <View testID="needs-you-workspace" class="min-h-0 min-w-0 flex-1 bg-background">
      <View class="shrink-0 gap-3 border-b border-border/70 px-6 py-4">
        <View class="flex-row items-center justify-between gap-3">
          <View class="gap-0.5">
            <Text class="text-lg font-semibold text-foreground">{t("needs_you.title")}</Text>
            <Text class="text-xs text-muted-foreground">{t("needs_you.description")}</Text>
          </View>
          <Text
            testID="needs-you-total"
            class="rounded-full bg-warning/15 px-2.5 py-0.5 font-mono text-xs font-semibold text-warning"
          >
            {String(allItems().length)}
          </Text>
        </View>
        <Scroll horizontal scrollbar={false} contentClass="flex-row items-center gap-1.5">
          <Each of={INBOX_FILTERS} key={(item) => item.id}>
            {(item) => {
              const selected = () => filter() === item().id;
              const count = () => countFor(item().id);
              return (
                <Button
                  testID={`needs-you-filter-${item().id}`}
                  selected={selected()}
                  class={`flex-row items-center gap-1.5 rounded-full border px-3 py-1 ${
                    selected()
                      ? "border-primary/60 bg-primary/15"
                      : "border-border bg-background hover:bg-muted"
                  }`}
                  onPress={() => filter.set(item().id)}
                >
                  <Text class={`text-xs ${selected() ? "text-primary" : "text-muted-foreground"}`}>
                    {t(item().labelKey)}
                  </Text>
                  <Text class="font-mono text-[10px] text-muted-foreground">{String(count())}</Text>
                </Button>
              );
            }}
          </Each>
        </Scroll>
      </View>
      <Scroll class="flex-1" contentClass="mx-auto w-full max-w-3xl gap-3 p-6">
        <If when={visibleItems().length === 0}>
          <View testID="needs-you-empty" class="items-center gap-2 rounded-xl border border-dashed border-border px-6 py-12">
            <Icon name="circle-check" size={24} color={token("success")} />
            <Text class="text-sm font-medium text-foreground">{t("needs_you.empty.title")}</Text>
            <Text class="text-xs text-muted-foreground">{t("needs_you.empty.description")}</Text>
          </View>
        </If>
        <Each of={visibleItems()} key={(item) => item.id}>
          {(item) => renderItem(item)}
        </Each>
      </Scroll>
    </View>
  );
}
