import { Scroll, Text, View, token } from "nsh";
import { Button } from "nsh/base";
import {
  formatApprovalDangerWarning,
  t,
  type PendingApproval,
  type PendingQuestion,
  type SessionMeta,
} from "../../../../packages/client-core";
import { Icon } from "../components/icon";
import { MobileQuestionCard } from "../components/question-card";
import { EmptyState, SectionHeader } from "../components/ui";
import type { MobileAppController } from "../connection";

export function InboxScreen(props: {
  controller: MobileAppController;
  onOpenSession: (sessionId: string) => void;
}) {
  const { controller } = props;
  const { store } = controller;

  const sessionTitle = (sessionId: string): string =>
    store.sessions().find((s) => s.id === sessionId)?.title || t("store.new_task");

  const approvalEntries = (): { sessionId: string; approval: PendingApproval }[] => {
    const out: { sessionId: string; approval: PendingApproval }[] = [];
    for (const [sessionId, list] of Object.entries(store.approvals())) {
      for (const approval of list) out.push({ sessionId, approval });
    }
    return out;
  };

  const questionEntries = (): { sessionId: string; question: PendingQuestion }[] => {
    const out: { sessionId: string; question: PendingQuestion }[] = [];
    for (const [sessionId, question] of Object.entries(store.questions())) {
      if (question && !question.awaitingDispatcher) out.push({ sessionId, question });
    }
    return out;
  };

  const runningSessions = (): SessionMeta[] =>
    store.sessions().filter((s) => Boolean(store.running()[s.id]));

  const isEmpty = () =>
    approvalEntries().length === 0 && questionEntries().length === 0 && runningSessions().length === 0;

  return (
    <View testID="mobile-inbox-screen" class="flex-1 bg-background">
      <Scroll class="flex-1">
        <View class="gap-5 px-4 py-4">
          <If when={isEmpty()}>
            <EmptyState
              icon="inbox"
              title={t("mobile.inbox.empty_title")}
              subtitle={t("mobile.inbox.empty_subtitle")}
            />
          </If>

          {/* Pending Approvals */}
          <If when={approvalEntries().length > 0}>
            <View class="gap-2.5">
              <SectionHeader
                icon="shield-alert"
                title={t("mobile.inbox.approvals_section")}
                count={approvalEntries().length}
              />
              <Each of={approvalEntries()} key={(e) => e.approval.requestId}>
                {(entry) => {
                  const dangerWarning = () => formatApprovalDangerWarning(entry().approval.dangerKey);
                  const offersSession = () => entry().approval.availableDecisions.includes("ApprovedForSession");
                  return (
                    <View
                      testID={`mobile-inbox-approval-${entry().approval.requestId}`}
                      class="gap-3 rounded-2xl border border-warning/40 bg-card p-4"
                    >
                      <View class="flex-row items-center justify-between gap-2">
                        <View class="min-w-0 flex-1 flex-row items-center gap-2">
                          <View class="rounded-md bg-warning/15 px-2 py-0.5">
                            <Text class="text-[11px] font-semibold text-warning">{entry().approval.tool}</Text>
                          </View>
                          <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm font-semibold text-foreground">
                            {sessionTitle(entry().sessionId)}
                          </Text>
                        </View>
                        <Button
                          class="rounded-full bg-muted px-2.5 py-1"
                          onPress={() => {
                            controller.hapticSelect();
                            store.openSession(entry().sessionId);
                            props.onOpenSession(entry().sessionId);
                          }}
                        >
                          <Text class="text-[11px] font-medium text-foreground">{t("mobile.inbox.open_session")}</Text>
                        </Button>
                      </View>
                      <If when={Boolean(entry().approval.dispatchProvenance)}>
                        <Button
                          class="flex-row flex-wrap items-center gap-1.5 rounded-xl bg-muted/60 px-2.5 py-1.5"
                          onPress={() => {
                            const originId = entry().approval.dispatchProvenance!.origin_session_id;
                            controller.hapticSelect();
                            store.openSession(originId);
                            props.onOpenSession(originId);
                          }}
                        >
                          <Icon name="waypoints" size={12} color={token("primary")} />
                          <Text class="text-xs font-medium text-foreground">
                            {t("needs_you.dispatched_by", {
                              bot:
                                entry().approval.dispatchProvenance!.origin_bot_name
                                ?? entry().approval.dispatchProvenance!.origin_bot_id
                                ?? t("notifications.default_session_name"),
                            })}
                          </Text>
                          <If when={Boolean(entry().approval.dispatchProvenance!.task_summary)}>
                            <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-left text-xs text-muted-foreground">
                              {`· ${entry().approval.dispatchProvenance!.task_summary}`}
                            </Text>
                          </If>
                        </Button>
                      </If>
                      <View class="rounded-xl border border-border/60 bg-tool-surface px-3 py-2.5">
                        <Text class="line-clamp-4 font-mono text-xs leading-5 text-foreground">
                          {entry().approval.detail}
                        </Text>
                      </View>
                      <If when={Boolean(dangerWarning())}>
                        <View class="rounded-xl border border-destructive/40 bg-destructive/10 px-3 py-2">
                          <Text class="text-xs font-medium text-destructive">{dangerWarning()!}</Text>
                        </View>
                      </If>
                      <If when={entry().approval.requestedWriteRoots.length > 0}>
                        <View class="gap-1">
                          <Text class="text-xs font-medium text-foreground">{t("approval.write_dirs")}</Text>
                          <Each of={entry().approval.requestedWriteRoots} key={(root) => root}>
                            {(root) => (
                              <Text style={{ userSelect: "text" }} class="font-mono text-xs text-muted-foreground">
                                {root()}
                              </Text>
                            )}
                          </Each>
                        </View>
                      </If>
                      <View class="flex-row gap-2">
                        <Button
                          testID={`inbox-allow-${entry().approval.requestId}`}
                          class="flex-1 items-center rounded-xl bg-primary py-2.5"
                          onPress={() => {
                            controller.hapticNotify("success");
                            store.answerApprovalForSession(entry().sessionId, "Allow", undefined, entry().approval.requestId);
                          }}
                        >
                          <Text class="text-xs font-semibold text-primary-foreground">{t("mobile.inbox.allow_once")}</Text>
                        </Button>
                        <If when={offersSession()}>
                          <Button
                            testID={`inbox-allow-session-${entry().approval.requestId}`}
                            class="flex-1 items-center rounded-xl border border-border bg-background py-2.5"
                            onPress={() => {
                              controller.hapticNotify("success");
                              store.answerApprovalForSession(entry().sessionId, "ApprovedForSession", undefined, entry().approval.requestId);
                            }}
                          >
                            <Text class="text-xs font-medium text-foreground">{t("mobile.inbox.allow_session")}</Text>
                          </Button>
                        </If>
                        <Button
                          testID={`inbox-deny-${entry().approval.requestId}`}
                          class="items-center rounded-xl border border-destructive/40 bg-destructive/5 px-3.5 py-2.5"
                          onPress={() => {
                            controller.hapticNotify("warning");
                            store.answerApprovalForSession(entry().sessionId, "Reject", undefined, entry().approval.requestId);
                          }}
                        >
                          <Text class="text-xs font-medium text-destructive">{t("mobile.inbox.deny")}</Text>
                        </Button>
                      </View>
                    </View>
                  );
                }}
              </Each>
            </View>
          </If>

          {/* Pending Questions */}
          <If when={questionEntries().length > 0}>
            <View class="gap-2.5">
              <SectionHeader
                icon="sparkles"
                title={t("mobile.inbox.questions_section")}
                count={questionEntries().length}
              />
              <Each of={questionEntries()} key={(e) => e.question.requestId}>
                {(entry) => {
                  const reqId = () => entry().question.requestId;
                  return (
                    <View
                      testID={`mobile-inbox-question-${reqId()}`}
                      class="gap-3 rounded-2xl border border-info/40 bg-card p-4"
                    >
                      <View class="flex-row items-center justify-between gap-2">
                        <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm font-semibold text-foreground">
                          {sessionTitle(entry().sessionId)}
                        </Text>
                        <Button
                          class="rounded-full bg-muted px-2.5 py-1"
                          onPress={() => {
                            controller.hapticSelect();
                            store.openSession(entry().sessionId);
                            props.onOpenSession(entry().sessionId);
                          }}
                        >
                          <Text class="text-[11px] font-medium text-foreground">{t("mobile.inbox.open_session")}</Text>
                        </Button>
                      </View>
                      <If when={Boolean(entry().question.dispatchProvenance)}>
                        <Button
                          class="flex-row flex-wrap items-center gap-1.5 rounded-xl bg-muted/60 px-2.5 py-1.5"
                          onPress={() => {
                            const originId = entry().question.dispatchProvenance!.origin_session_id;
                            controller.hapticSelect();
                            store.openSession(originId);
                            props.onOpenSession(originId);
                          }}
                        >
                          <Icon name="waypoints" size={12} color={token("primary")} />
                          <Text class="text-xs font-medium text-foreground">
                            {t("needs_you.dispatched_by", {
                              bot:
                                entry().question.dispatchProvenance!.origin_bot_name
                                ?? entry().question.dispatchProvenance!.origin_bot_id
                                ?? t("notifications.default_session_name"),
                            })}
                          </Text>
                          <If when={Boolean(entry().question.escalatedReason || entry().question.dispatchProvenance!.task_summary)}>
                            <Text style={{ numberOfLines: 2 }} class="min-w-0 flex-1 text-left text-xs text-muted-foreground">
                              {`· ${entry().question.escalatedReason ?? entry().question.dispatchProvenance!.task_summary}`}
                            </Text>
                          </If>
                        </Button>
                      </If>
                      <MobileQuestionCard
                        controller={controller}
                        sessionId={entry().sessionId}
                        question={entry().question}
                        compact
                      />
                    </View>
                  );
                }}
              </Each>
            </View>
          </If>

          {/* Running Sessions */}
          <If when={runningSessions().length > 0}>
            <View class="gap-2.5">
              <SectionHeader
                icon="loader-circle"
                title={t("mobile.inbox.running_section")}
                count={runningSessions().length}
              />
              <Each of={runningSessions()} key={(s) => s.id}>
                {(session) => (
                  <Button
                    class="flex-row items-center justify-between gap-2.5 rounded-2xl border border-border/80 bg-card px-4 py-3.5"
                    onPress={() => {
                      controller.hapticSelect();
                      store.openSession(session().id);
                      props.onOpenSession(session().id);
                    }}
                  >
                    <View class="min-w-0 flex-1 flex-row items-center gap-2.5">
                      <Icon name="loader-circle" size={15} class="animate-spin" color={token("primary")} />
                      <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-sm font-medium text-foreground">
                        {session().title || t("store.new_task")}
                      </Text>
                    </View>
                    <Icon name="chevron-right" size={16} color={token("muted-foreground")} />
                  </Button>
                )}
              </Each>
            </View>
          </If>
        </View>
      </Scroll>
    </View>
  );
}
