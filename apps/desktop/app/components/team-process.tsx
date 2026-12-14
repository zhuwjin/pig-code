import { Clipboard, effect, List, Scroll, signal, Text, token, View } from "nsh";
import { Button } from "nsh/base";
import {
  formatCompactDuration,
  formatDuration,
  isExecTool,
  isTaskTool,
  lastNonEmptyLine,
  toolIcon,
  toolLabel,
} from "../conversation";
import { t, tCount } from "../i18n";
import type { TeamActivityStep } from "../protocol";
import { toggleExpanded, type UiContext } from "../ui-context";
import { Disclosure, DisclosureTrigger } from "./disclosure";
import { Icon } from "./icon";
import { ReasoningView } from "./reasoning-view";
import { MemoryToolBody, TeamTaskToolBody } from "./tool-card";

const TEAM_PROCESS_MAX_HEIGHT = 380;

type ActivityCategory = "grep" | "glob" | "command" | "web_search" | "reasoning" | "tools";
const ACTIVITY_CATEGORY_ORDER: ActivityCategory[] = [
  "grep",
  "glob",
  "command",
  "web_search",
  "reasoning",
  "tools",
];

function stepCategory(step: TeamActivityStep): ActivityCategory {
  if (step.kind === "reasoning") return "reasoning";
  const tool = step.tool ?? "";
  if (tool === "Grep") return "grep";
  if (tool === "Glob") return "glob";
  if (isExecTool(tool) || tool === "WriteStdin") return "command";
  if (tool === "WebSearch") return "web_search";
  return "tools";
}

/**
 * Return true when a completed Team Channel Bot turn invoked at least one tool.
 * Pure conversational replies that only contain internal reasoning hide the
 * collapsed process summary bar once settled to avoid visual noise.
 */
export function hasVisibleCompletedProcessSteps(
  steps?: readonly TeamActivityStep[] | null,
): boolean {
  if (!steps || steps.length === 0) return false;
  return steps.some((step) => step.kind === "tool");
}

export function teamProcessSummary(
  steps: readonly TeamActivityStep[],
  durationMs?: number | null,
): string {
  const counts = new Map<ActivityCategory, { count: number; failures: number }>();
  for (const step of steps) {
    const category = stepCategory(step);
    const current = counts.get(category) ?? { count: 0, failures: 0 };
    current.count += 1;
    if (step.kind === "tool" && step.status === "error") {
      current.failures += 1;
    }
    counts.set(category, current);
  }
  const parts: string[] = [];
  if (durationMs && durationMs > 0) {
    parts.push(formatDuration(durationMs, t("turn.worked_for")));
  }
  for (const category of ACTIVITY_CATEGORY_ORDER) {
    const current = counts.get(category);
    if (!current) continue;
    const summary = tCount(`messages.activity.${category}`, current.count);
    const failures = current.failures
      ? tCount("messages.activity.failures", current.failures)
      : "";
    parts.push(`${summary}${failures}`);
  }
  return parts.length > 0 ? parts.join(" · ") : t("turn.processed");
}

function StepDetailBox(props: UiContext & {
  copyId: string;
  label: string;
  text: () => string;
  error?: boolean;
}) {
  const copied = () => props.store.copiedItems()[props.copyId] ?? false;
  return (
    <View class="overflow-hidden rounded-lg border border-border bg-tool-surface">
      <View class="h-6 flex-row items-center justify-between border-b border-border/80 px-2.5">
        <Text class="text-[11px] text-muted-foreground">{props.label}</Text>
        <Button
          testID={`copy-${props.copyId}`}
          accessibilityLabel={t("common.copy")}
          class="h-5 w-5 items-center justify-center rounded hover:bg-accent"
          onPress={() => {
            void Clipboard.writeText(props.text()).then(() => props.store.markCopied(props.copyId));
          }}
        >
          <Icon
            name={copied() ? "check" : "copy"}
            size={11}
            color={token(copied() ? "success" : "muted-foreground")}
          />
        </Button>
      </View>
      <Scroll class="w-full" style={{ maxHeight: 220 }} scrollbar bounces={false}>
        <View selectable class="px-2.5 py-2">
          <Text
            style={{ userSelect: "text" }}
            class={props.error
              ? "font-mono text-xs leading-5 text-destructive"
              : "font-mono text-xs leading-5 text-foreground"}
          >
            {props.text()}
          </Text>
        </View>
      </Scroll>
    </View>
  );
}

function TeamStepRow(props: UiContext & {
  scopeId: string;
  botId?: string;
  channelId?: string;
  step: () => TeamActivityStep;
}) {
  const step = () => props.step();
  const expandKey = () => `team-step-${props.scopeId}-${step().id}`;
  const open = () => props.store.isExpanded(expandKey());
  const isRunning = () => step().status === "running";
  const isError = () => step().status === "error";
  const isReasoning = () => step().kind === "reasoning";
  const isMemoryTool = () => !isReasoning() && (step().tool === "MemoryUpdate" || step().tool === "MemorySearch");
  const isTaskStep = () => !isReasoning() && isTaskTool(step().tool ?? "");
  const detailText = () => (step().detail ?? "").trim();
  const summaryText = () => (step().summary ?? "").trim();
  const outputText = () => (step().output ?? "").trim();
  const hasExpandableDetail = () => {
    if (isReasoning()) return detailText().length > 0;
    return detailText().length > 0 || outputText().length > 0 || isMemoryTool() || isTaskStep();
  };
  const reasoningHeading = () => {
    if (isRunning()) return t("team.process.reasoning_running");
    const dur = step().duration_ms;
    if (dur && dur > 0) return formatDuration(dur, t("messages.thought_for"));
    return t("team.process.reasoning_label");
  };
  const reasoningPreview = () => lastNonEmptyLine(detailText());
  const toolDisplaySummary = () => summaryText() || lastNonEmptyLine(detailText());
  const showInputBox = () => detailText().length > 0 && detailText() !== summaryText();

  return (
    <Disclosure
      open={() => open() && hasExpandableDetail()}
      customTrigger
      contentTestID={`team-step-detail-${props.scopeId}-${step().id}`}
      contentClass="ml-5 gap-1.5 pt-1 pb-1"
      content={
        <>
          <If when={isReasoning()}>
            <View class="rounded-lg border border-border/70 bg-muted/30 px-2.5 py-1.5">
              <ReasoningView
                text={detailText}
                accessibilityLabel={t("team.process.reasoning_label")}
              />
            </View>
          </If>
          <If when={!isReasoning() && isMemoryTool()}>
            <MemoryToolBody
              {...props}
              id={`team-${props.scopeId}-${step().id}`}
              tool={step().tool ?? "MemoryUpdate"}
              detail={detailText}
              output={outputText}
              error={isError()}
              botId={props.botId}
              channelId={props.channelId}
            />
          </If>
          <If when={!isReasoning() && isTaskStep()}>
            <TeamTaskToolBody
              {...props}
              id={`team-${props.scopeId}-${step().id}`}
              tool={step().tool ?? "TaskUpdate"}
              detail={detailText}
              output={outputText}
              error={isError()}
              channelId={props.channelId}
            />
          </If>
          <If when={!isReasoning() && !isMemoryTool() && !isTaskStep()}>
            <If when={showInputBox()}>
              <StepDetailBox
                {...props}
                copyId={`${expandKey()}-in`}
                label={t("team.process.detail_input")}
                text={detailText}
              />
            </If>
            <If when={outputText().length > 0}>
              <StepDetailBox
                {...props}
                copyId={`${expandKey()}-out`}
                label={t("team.process.detail_output")}
                text={outputText}
                error={isError()}
              />
            </If>
            <If when={!showInputBox() && outputText().length === 0}>
              <Text class="px-1 text-xs text-muted-foreground">
                {t("team.process.no_output")}
              </Text>
            </If>
          </If>
        </>
      }
    >
      <DisclosureTrigger
        role="button"
        testID={`team-step-${props.scopeId}-${step().id}`}
        accessibilityState={hasExpandableDetail() ? { expanded: open() } : undefined}
        class="group w-full min-w-0 flex-row items-center gap-2 py-1"
        onPress={() => {
          if (hasExpandableDetail()) {
            toggleExpanded(props, expandKey());
          }
        }}
      >
        {(hovered) => (
          <>
            <If when={isReasoning()}>
              <If
                when={isRunning()}
                else={<Icon name="brain" size={13} color={token(hovered() ? "foreground" : "muted-foreground")} />}
              >
                <Icon name="loader-circle" size={13} class="animate-spin" color={token("primary")} />
              </If>
              <Text class={hovered() ? "shrink-0 text-xs font-medium text-foreground" : "shrink-0 text-xs font-medium text-muted-foreground"}>
                {reasoningHeading()}
              </Text>
              <If when={!open() && reasoningPreview().length > 0}>
                <Text style={{ numberOfLines: 1 }} class={hovered() ? "min-w-0 flex-1 text-left text-xs text-foreground" : "min-w-0 flex-1 text-left text-xs text-muted-foreground"}>
                  {reasoningPreview()}
                </Text>
              </If>
              <If when={open() || reasoningPreview().length === 0}>
                <View class="flex-1" />
              </If>
            </If>

            <If when={!isReasoning()}>
              <If when={Boolean(step().approval_pending)}>
                <Icon name="clock" size={13} color={token("warning")} />
              </If>
              <If when={!step().approval_pending && isRunning()}>
                <Icon name="loader-circle" size={13} class="animate-spin" color={token("primary")} />
              </If>
              <If when={!step().approval_pending && isError()}>
                <Icon name="circle-alert" size={13} color={token("destructive")} />
              </If>
              <If when={!step().approval_pending && !isRunning() && !isError()}>
                <Icon name={toolIcon(step().tool ?? "")} size={13} color={token(hovered() ? "foreground" : "muted-foreground")} />
              </If>
              <Text
                class={isError()
                  ? "shrink-0 text-xs font-medium text-destructive"
                  : hovered()
                    ? "shrink-0 text-xs font-medium text-foreground"
                    : "shrink-0 text-xs font-medium text-muted-foreground"}
              >
                {toolLabel(step().tool ?? "", isRunning())}
              </Text>
              <If when={toolDisplaySummary().length > 0}>
                <Text
                  style={{ numberOfLines: 1 }}
                  class={hovered()
                    ? "min-w-0 flex-1 text-left font-mono text-xs text-foreground"
                    : "min-w-0 flex-1 text-left font-mono text-xs text-muted-foreground"}
                >
                  {toolDisplaySummary()}
                </Text>
              </If>
              <If when={toolDisplaySummary().length === 0}>
                <View class="flex-1" />
              </If>
              <If when={Boolean(step().approval_pending)}>
                <Text class="shrink-0 rounded bg-warning/15 px-1.5 py-0.5 text-[10px] font-medium text-warning">
                  {t("team.process.approval_waiting")}
                </Text>
              </If>
              <If when={!step().approval_pending && isError()}>
                <Text class="shrink-0 rounded bg-destructive/10 px-1.5 py-0.5 text-[10px] font-medium text-destructive">
                  {t("team.process.status_error")}
                </Text>
              </If>
              <If when={!step().approval_pending && !isRunning() && !isError()}>
                <If when={(step().duration_ms ?? 0) > 0}>
                  <Text class="shrink-0 font-mono text-[11px] text-muted-foreground">
                    {formatCompactDuration(step().duration_ms ?? 0)}
                  </Text>
                </If>
                <Icon name="check" size={12} color={token("success")} />
              </If>
            </If>

            <If when={hasExpandableDetail()}>
              <Icon
                name={open() ? "chevron-down" : "chevron-right"}
                size={12}
                color={token(hovered() ? "foreground" : "muted-foreground")}
              />
            </If>
          </>
        )}
      </DisclosureTrigger>
    </Disclosure>
  );
}

export interface TeamProcessFoldProps extends UiContext {
  id: string;
  botId?: string;
  channelId?: string;
  steps: () => TeamActivityStep[];
  durationMs?: () => number | null | undefined;
  startedAtMs?: () => number | null | undefined;
  live?: boolean;
}

export function TeamProcessFold(props: TeamProcessFoldProps) {
  const foldKey = () => `team-proc-${props.id}`;
  const liveCollapsed = signal(false);
  const now = signal(Date.now());

  if (props.live) {
    effect(() => {
      now.set(Date.now());
      const timer = setInterval(() => now.set(Date.now()), 1000);
      return () => clearInterval(timer);
    });
  }

  const open = () => (props.live ? !liveCollapsed() : props.store.isExpanded(foldKey()));
  const toggle = () => {
    if (props.live) {
      liveCollapsed.set(!liveCollapsed());
    } else {
      toggleExpanded(props, foldKey());
    }
  };
  const hasErrors = () => props.steps().some((step) => step.status === "error");
  const headerText = () => {
    const list = props.steps();
    if (props.live) {
      const started = props.startedAtMs?.();
      const elapsed = started && started > 0 ? Math.max(0, now() - started) : 0;
      const working = elapsed > 0
        ? formatDuration(elapsed, t("messages.working_for"))
        : t("team.stream.thinking");
      return list.length > 0
        ? `${working} · ${t("team.process.live_steps", { count: String(list.length) })}`
        : working;
    }
    return teamProcessSummary(list, props.durationMs?.());
  };

  return (
    <View testID={`team-process-${props.id}`} class="w-full min-w-0">
      <Disclosure
        open={() => open() && props.steps().length > 0}
        customTrigger
        contentTestID={`team-process-body-${props.id}`}
        rail
        content={
          <Scroll
            class="w-full"
            style={{ maxHeight: TEAM_PROCESS_MAX_HEIGHT }}
            scrollbar
            bounces={false}
          >
            <List
              viewport="parent"
              class="w-full"
              contentClass="gap-1 pr-4"
              each={props.steps()}
              keyExtractor={(step) => step.id}
              estimatedItemSize={28}
            >
              {(step) => (
                <TeamStepRow
                  {...props}
                  scopeId={props.id}
                  botId={props.botId}
                  channelId={props.channelId}
                  step={step}
                />
              )}
            </List>
          </Scroll>
        }
      >
        <DisclosureTrigger
          role="button"
          testID={`team-process-toggle-${props.id}`}
          accessibilityLabel={t(open() ? "team.process.collapse" : "team.process.expand")}
          accessibilityState={{ expanded: open() }}
          class="group flex-row items-center gap-1.5 self-start py-0.5"
          onPress={toggle}
        >
          {(hovered) => (
            <>
              <If when={Boolean(props.live)}>
                <Icon name="loader-circle" size={12} class="animate-spin" color={token("primary")} />
              </If>
              <If when={!props.live && hasErrors()}>
                <Icon name="circle-alert" size={13} color={token("destructive")} />
              </If>
              <If when={!props.live && !hasErrors()}>
                <Icon name="list-collapse" size={13} color={token(hovered() ? "foreground" : "muted-foreground")} />
              </If>
              <Text
                style={{ numberOfLines: 1 }}
                class={hasErrors() && !props.live
                  ? "min-w-0 shrink text-xs text-destructive"
                  : hovered()
                    ? "min-w-0 shrink text-xs text-foreground"
                    : "min-w-0 shrink text-xs text-muted-foreground"}
              >
                {headerText()}
              </Text>
              <Icon
                name={open() ? "chevron-down" : "chevron-right"}
                size={12}
                color={token(hovered() ? "foreground" : "muted-foreground")}
              />
            </>
          )}
        </DisclosureTrigger>
      </Disclosure>
    </View>
  );
}
