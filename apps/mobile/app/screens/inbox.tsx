import { Scroll, Text, View, signal, token } from "nsh";
import { Button, Input } from "nsh/base";
import {
  t,
  type PendingApproval,
  type PendingQuestion,
  type SessionMeta,
} from "../../../../packages/client-core";
import { Icon } from "../components/icon";
import type { MobileAppController } from "../connection";

export function InboxScreen(props: {
  controller: MobileAppController;
  onOpenSession: (sessionId: string) => void;
}) {
  const { controller } = props;
  const { store } = controller;
  const customAnswers = signal<Record<string, string>>({});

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
      if (question) out.push({ sessionId, question });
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
            <View class="items-center justify-center gap-2 px-6 py-20">
              <Icon name="inbox" size={34} color={token("muted-foreground")} />
              <Text class="text-base font-medium text-foreground">{t("mobile.inbox.empty_title")}</Text>
              <Text class="text-center text-xs text-muted-foreground">{t("mobile.inbox.empty_subtitle")}</Text>
            </View>
          </If>

          {/* Pending Approvals */}
          <If when={approvalEntries().length > 0}>
            <View class="gap-2.5">
              <Text class="text-xs font-semibold uppercase text-muted-foreground">
                {`${t("mobile.inbox.approvals_section")} (${approvalEntries().length})`}
              </Text>
              <Each of={approvalEntries()} key={(e) => e.approval.requestId}>
                {(entry) => (
                  <View
                    testID={`mobile-inbox-approval-${entry().approval.requestId}`}
                    class="gap-2.5 rounded-2xl border border-warning/40 bg-card p-4"
                  >
                    <View class="flex-row items-center justify-between gap-2">
                      <Text class="min-w-0 flex-1 truncate text-sm font-medium text-foreground">
                        {sessionTitle(entry().sessionId)}
                      </Text>
                      <Button
                        class="rounded-lg bg-muted px-2.5 py-1"
                        onPress={() => {
                          store.openSession(entry().sessionId);
                          props.onOpenSession(entry().sessionId);
                        }}
                      >
                        <Text class="text-[11px] text-foreground">{t("mobile.inbox.open_session")}</Text>
                      </Button>
                    </View>
                    <Text class="text-xs font-semibold text-warning">{entry().approval.tool}</Text>
                    <Text class="line-clamp-4 rounded-lg bg-muted/40 p-2.5 font-mono text-xs text-foreground">
                      {entry().approval.detail}
                    </Text>
                    <View class="flex-row gap-2 pt-1">
                      <Button
                        testID={`inbox-allow-${entry().approval.requestId}`}
                        class="flex-1 items-center rounded-xl bg-primary py-2.5"
                        onPress={() => {
                          controller.hapticNotify("success");
                          store.answerApprovalForSession(entry().sessionId, "Allow");
                        }}
                      >
                        <Text class="text-xs font-medium text-primary-foreground">{t("mobile.inbox.allow_once")}</Text>
                      </Button>
                      <Button
                        testID={`inbox-allow-session-${entry().approval.requestId}`}
                        class="flex-1 items-center rounded-xl border border-border py-2.5"
                        onPress={() => {
                          controller.hapticNotify("success");
                          store.answerApprovalForSession(entry().sessionId, "ApprovedForSession");
                        }}
                      >
                        <Text class="text-xs font-medium text-foreground">{t("mobile.inbox.allow_session")}</Text>
                      </Button>
                      <Button
                        testID={`inbox-deny-${entry().approval.requestId}`}
                        class="items-center rounded-xl border border-destructive/40 px-3.5 py-2.5"
                        onPress={() => {
                          controller.hapticNotify("warning");
                          store.answerApprovalForSession(entry().sessionId, "Reject");
                        }}
                      >
                        <Text class="text-xs font-medium text-destructive">{t("mobile.inbox.deny")}</Text>
                      </Button>
                    </View>
                  </View>
                )}
              </Each>
            </View>
          </If>

          {/* Pending Questions */}
          <If when={questionEntries().length > 0}>
            <View class="gap-2.5">
              <Text class="text-xs font-semibold uppercase text-muted-foreground">
                {`${t("mobile.inbox.questions_section")} (${questionEntries().length})`}
              </Text>
              <Each of={questionEntries()} key={(e) => e.question.requestId}>
                {(entry) => {
                  const first = () => entry().question.questions[0];
                  const reqId = () => entry().question.requestId;
                  return (
                    <View
                      testID={`mobile-inbox-question-${reqId()}`}
                      class="gap-2.5 rounded-2xl border border-info/40 bg-card p-4"
                    >
                      <View class="flex-row items-center justify-between gap-2">
                        <Text class="min-w-0 flex-1 truncate text-sm font-medium text-foreground">
                          {sessionTitle(entry().sessionId)}
                        </Text>
                        <Button
                          class="rounded-lg bg-muted px-2.5 py-1"
                          onPress={() => {
                            store.openSession(entry().sessionId);
                            props.onOpenSession(entry().sessionId);
                          }}
                        >
                          <Text class="text-[11px] text-foreground">{t("mobile.inbox.open_session")}</Text>
                        </Button>
                      </View>
                      <Text class="text-sm text-foreground">{first()?.question ?? ""}</Text>
                      <View class="flex-row flex-wrap gap-2">
                        <Each of={first()?.options ?? []} key={(o) => o.label}>
                          {(opt) => (
                            <Button
                              class="rounded-xl border border-border bg-muted/50 px-3 py-2"
                              onPress={() => {
                                controller.hapticNotify("success");
                                store.answerQuestionForSession(entry().sessionId, [[opt().label]]);
                              }}
                            >
                              <Text class="text-xs font-medium text-foreground">{opt().label}</Text>
                            </Button>
                          )}
                        </Each>
                      </View>
                      <View class="flex-row items-center gap-2 pt-1">
                        <Input
                          value={customAnswers()[reqId()] ?? ""}
                          placeholder={t("mobile.inbox.custom_answer")}
                          onChange={({ value }) =>
                            customAnswers.update((all) => ({ ...all, [reqId()]: value }))
                          }
                          class="flex-1 rounded-xl border border-border bg-background px-3 py-2 text-xs text-foreground"
                        />
                        <Button
                          class="rounded-xl bg-primary px-3.5 py-2"
                          onPress={() => {
                            const text = (customAnswers()[reqId()] ?? "").trim();
                            if (!text) return;
                            controller.hapticNotify("success");
                            store.answerQuestionForSession(entry().sessionId, [[text]]);
                            customAnswers.update((all) => ({ ...all, [reqId()]: "" }));
                          }}
                        >
                          <Text class="text-xs font-medium text-primary-foreground">
                            {t("mobile.inbox.submit_answers")}
                          </Text>
                        </Button>
                      </View>
                    </View>
                  );
                }}
              </Each>
            </View>
          </If>

          {/* Running Sessions */}
          <If when={runningSessions().length > 0}>
            <View class="gap-2.5">
              <Text class="text-xs font-semibold uppercase text-muted-foreground">
                {`${t("mobile.inbox.running_section")} (${runningSessions().length})`}
              </Text>
              <Each of={runningSessions()} key={(s) => s.id}>
                {(session) => (
                  <Button
                    class="flex-row items-center justify-between rounded-2xl border border-border bg-card px-4 py-3"
                    onPress={() => {
                      controller.hapticSelect();
                      store.openSession(session().id);
                      props.onOpenSession(session().id);
                    }}
                  >
                    <View class="min-w-0 flex-1 flex-row items-center gap-2.5">
                      <View class="h-2 w-2 rounded-full bg-primary" />
                      <Text class="min-w-0 flex-1 truncate text-sm font-medium text-foreground">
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
