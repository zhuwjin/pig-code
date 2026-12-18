import { computed, effect, keymap, linkedSignal, Scroll, Text, View } from "nsh";
import { Button, Input, TextView } from "nsh/base";
import { t } from "../i18n";
import type { MessageKey } from "../i18n";
import type { PendingApproval } from "../protocol";
import type { UiContext } from "../ui-context";

function dangerText(key?: string | null): string | null {
  const reasons: Record<string, MessageKey> = {
    fork_bomb: "approval.danger.fork_bomb",
    rm_rf_root: "approval.danger.rm_rf_root",
    disk_format: "approval.danger.disk_format",
    dd_block: "approval.danger.dd_block",
    shutdown: "approval.danger.shutdown",
    chmod_root: "approval.danger.chmod_root",
    chmod_world_writable: "approval.danger.chmod_world_writable",
    pipe_to_shell: "approval.danger.pipe_to_shell",
    git_force_push: "approval.danger.git_force_push",
    dynamic_command: "approval.danger.dynamic_command",
  };
  return key && reasons[key] ? t("approval.danger.prefix", { reason: t(reasons[key]) }) : null;
}

export function ApprovalCard(props: UiContext & {
  approval: PendingApproval;
  sessionId?: string;
  botName?: string;
}) {
  const requestId = computed(() => props.approval.requestId);
  const revise = linkedSignal(() => {
    void requestId();
    return false;
  });
  const feedback = linkedSignal(() => {
    void requestId();
    return "";
  });
  const answer = (decision: Parameters<UiContext["store"]["answerApproval"]>[0], text?: string) => {
    if (props.sessionId) {
      props.store.answerApprovalForSession(props.sessionId, decision, text);
    } else {
      props.store.answerApproval(decision, text);
    }
  };
  const plan = () => props.approval.tool === "ExitPlanMode";
  const networkEgress = () => props.approval.tool === "NetworkEgress";
  const offersSession = () => props.approval.availableDecisions.includes("ApprovedForSession");
  const offersProject = () => props.approval.availableDecisions.includes("approved_for_project");
  const warning = () => dangerText(props.approval.dangerKey);
  const submitRevision = () => {
    const text = feedback().trim();
    if (text) answer("Reject", text);
  };
  effect(() => {
    if (props.sessionId) return;
    return keymap.bind({
      enter: () => {
        if (revise()) submitRevision();
        else answer("Allow");
      },
      "ctrl+enter": () => answer(offersSession() ? "ApprovedForSession" : "Allow"),
      escape: () => answer("Reject"),
    }, { when: "always" });
  });
  // Security-critical approval prompts intentionally bypass plugin theme slot
  // overrides so third-party style packs cannot spoof, hide, or disguise
  // approval boundaries or action buttons.
  return (
    <View
      testID="approval-card"
      class="gap-3 rounded-xl border-2 border-warning/60 bg-card p-4 shadow-sm"
    >
      <View class="flex-row items-center gap-2">
        <View class="h-2 w-2 rounded-full bg-warning" />
        <Text class="text-sm font-semibold text-foreground">
          {props.botName ? `${props.botName} · ` : ""}
          {plan()
            ? t("approval.plan_prompt")
            : networkEgress()
              ? t("approval.network_egress_prompt")
              : t("approval.tool_prompt", { tool: props.approval.tool })}
        </Text>
      </View>
      <If when={networkEgress()}>
        <Text class="text-xs text-muted-foreground">{t("approval.network_egress_hint")}</Text>
      </If>
      <If when={warning()}>
        <Text class="text-sm text-destructive">{warning()}</Text>
      </If>
      <If when={plan()}>
        <View class="max-h-64 overflow-hidden rounded-(--radius) bg-background p-3">
          <TextView
            markdown={props.approval.detail}
            selectable
            classes={{ root: "text-sm leading-6 text-foreground", codeBlock: "bg-tool-surface" }}
          />
        </View>
      </If>
      <If when={!plan()}>
        <Scroll class="max-h-52 rounded-(--radius) bg-background">
          <Text style={{ userSelect: "text" }} class="p-3 font-mono text-xs leading-5 text-foreground">
            {props.approval.tool === "ExecCommand" ? `$ ${props.approval.detail}` : props.approval.detail}
          </Text>
        </Scroll>
      </If>
      <If when={props.approval.requestedWriteRoots.length > 0}>
        <View class="gap-1">
          <Text class="text-xs font-medium text-foreground">{t("approval.write_dirs")}</Text>
          <Each of={props.approval.requestedWriteRoots} key={(root) => root}>
            {(root) => <Text style={{ userSelect: "text" }} class="font-mono text-xs text-muted-foreground">{root()}</Text>}
          </Each>
        </View>
      </If>
      <If when={!plan() && !networkEgress()}>
        <Text style={{ numberOfLines: 1 }} class="text-xs text-muted-foreground">{t("approval.cwd", { cwd: props.store.cwd() })}</Text>
      </If>
      <If when={revise()}>
        <Input
          testID="plan-revision-input"
          value={feedback()}
          onChange={({ value: text }) => feedback.set(text)}
          onSubmit={submitRevision}
          submitBehavior="submit"
          autoFocus
          placeholder={t("approval.revise_placeholder")}
          class="rounded-(--radius) border border-border bg-background px-3 py-2 selection:bg-foreground text-sm text-foreground placeholder:text-muted-foreground"
        />
      </If>
      <View class="flex-row flex-wrap items-center justify-end gap-2">
        <If when={plan()}>
          <Button
            testID="plan-revise"
            class="rounded-(--radius) border border-border px-3 py-2 hover:bg-muted"
            onPress={() => revise.update((value) => !value)}
          >
            <Text class="text-sm text-foreground">{t(revise() ? "approval.cancel_revise" : "approval.revise_plan")}</Text>
          </Button>
        </If>
        <If when={offersProject()}>
          <Button
            testID="approval-project"
            class="rounded-(--radius) border border-border px-3 py-2 hover:bg-muted"
            onPress={() => answer("approved_for_project")}
          >
            <Text class="text-sm text-foreground">{t("approval.allow_project")}</Text>
          </Button>
        </If>
        <If when={offersSession()}>
          <Button
            testID="approval-session"
            class="rounded-(--radius) border border-border px-3 py-2 hover:bg-muted"
            onPress={() => answer("ApprovedForSession")}
          >
            <Text class="text-sm text-foreground">
              {t(networkEgress() ? "approval.allow_domain_session" : "approval.allow_session")}
            </Text>
          </Button>
        </If>
        <If when={!revise()}>
          <Button
            testID="approval-reject"
            class="rounded-(--radius) border border-border px-3 py-2 hover:bg-muted"
            onPress={() => answer("Reject")}
          >
            <Text class="text-sm text-foreground">{t("approval.deny")}</Text>
          </Button>
          <Button
            testID="approval-allow"
            class="rounded-(--radius) bg-primary px-4 py-2"
            onPress={() => answer("Allow")}
          >
            <Text class="text-sm text-primary-foreground">{t(plan() ? "approval.approve_plan" : "approval.allow")}</Text>
          </Button>
        </If>
        <If when={revise()}>
          <Button
            testID="plan-revision-submit"
            disabled={!feedback().trim()}
            class="rounded-(--radius) bg-primary px-4 py-2 disabled:opacity-40"
            onPress={submitRevision}
          >
            <Text class="text-sm text-primary-foreground">{t("approval.submit_revisions")}</Text>
          </Button>
        </If>
      </View>
    </View>
  );
}
