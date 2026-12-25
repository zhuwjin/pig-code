import {
  Accessor,
  Clipboard,
  ErrorBoundary,
  List,
  Scroll,
  Text,
  View,
  computed,
  effect,
  linkedSignal,
  openUrl,
  signal,
  token,
} from "nsh";
import { Button } from "nsh/base";
import {
  activeActivityPreviewItem,
  activitySummary,
  activityToolCount,
  changeTotals,
  effectiveToolName,
  formatClock,
  formatCompactDuration,
  formatDuration,
  formatTokens,
  groupConversationActivity,
  mentionSegments,
  orbVariantForActiveTurn,
  orbVariantForTool,
  parseMemorySearch,
  parseMemoryUpdate,
  parseTaskMessageEnvelope,
  parseTaskTool,
  parseUiActionEnvelope,
  partialJsonField,
  pathParts,
  readLineCount,
  streamingDiffCounts,
  streamingToolInputPreview,
  t,
  tCount,
  taskStatusLabel,
  toolIcon,
  toolLabel,
  turnDurationMs,
  turnSpeed,
  userMessageIsLong,
  type ChatItem,
  type ConversationRow,
  type ExpertItem,
  type MarkdownItem,
  type NoteItem,
  type NotificationItem,
  type SessionNotification,
  type ToolItem,
  type TurnState,
  type UserItem,
} from "../../../../packages/client-core";
import type { MobileAppController } from "../connection";
import { MobileDisclosure } from "./disclosure";
import { ActivityOrb } from "./activity-orb";
import { Icon } from "./icon";
import { MarkdownView } from "./markdown";
import { SessionImageTile } from "./session-image";

export interface MobileRowContext {
  controller: MobileAppController;
  sessionId: string;
  textFor: (item: MarkdownItem) => string;
  onSelectTool: (tool: ToolItem) => void;
  onImage: (src: string, label?: string) => void;
  onOpenSummary: (summary: string) => void;
  onOpenSession?: (sessionId: string) => void;
  activityPreview?: boolean;
}

const REASONING_PREVIEW_LIMIT = 8000;
const ACTIVITY_MAX_HEIGHT = 360;

function formatToolSummary(item: ToolItem): string {
  if (item.tool === "MemoryUpdate") {
    const parsed = parseMemoryUpdate(item.detail, item.output);
    if (parsed) {
      return [parsed.file, parsed.action].filter(Boolean).join(" · ");
    }
  }
  if (item.tool === "MemorySearch") {
    const parsed = parseMemorySearch(item.detail, item.output);
    if (parsed) {
      return parsed.query || parsed.file || parsed.scope || "";
    }
  }
  const taskParsed = parseTaskTool(item.tool, item.detail, item.output);
  if (taskParsed?.task) {
    const ref = taskParsed.task.number > 0 ? `#${taskParsed.task.number}` : "";
    return [ref, taskParsed.task.title].filter(Boolean).join(" · ");
  }
  if (item.summary) return item.summary.split(/\s+/).join(" ");
  if (item.status === "input") {
    return streamingToolInputPreview(item.tool, item.detail);
  }
  if ((item.tool === "Write" || item.tool === "Edit" || item.tool === "ApplyPatch") && !item.summary) {
    const path = partialJsonField(item.detail, "path");
    if (path) return path;
  }
  return item.detail.split(/\s+/).join(" ") || "…";
}

function UserRow(props: MobileRowContext & { item: Accessor<UserItem> }) {
  const item = () => props.item();
  const { store } = props.controller;
  const taskMsg = () => parseTaskMessageEnvelope(item().text);
  const uiAction = () => (taskMsg() === null ? parseUiActionEnvelope(item().text) : null);
  const displayText = () => taskMsg()?.content ?? item().text;
  const long = () => userMessageIsLong(displayText());
  const open = () => store.isExpanded(`user-${item().id}`);
  const copied = () => Boolean(store.copiedItems()[`user-copy-${item().id}`]);
  const segments = () => mentionSegments(
    displayText(),
    item().files ?? [],
    item().imageNums?.length ?? 0,
    item().skills ?? [],
  );

  return (
    <View class="items-end gap-1">
      <If when={uiAction() !== null}>
        {() => {
          const action = () => uiAction()!;
          const previewFields = () => (open() ? action().fields : action().fields.slice(0, 4));
          return (
            <View class="w-full items-end gap-1">
              <View class="flex-row items-center gap-1 pr-1">
                <Icon name="sparkles" size={11} color={token("primary")} />
                <Text class="text-[11px] text-muted-foreground">
                  {action().ui
                    ? t("messages.ui_action.source", { ui: action().ui })
                    : t("messages.ui_action.source_plain")}
                </Text>
              </View>
              <View
                testID={`mobile-user-ui-action-${item().id}`}
                class="max-w-[85%] gap-2 rounded-2xl border border-border bg-accent/60 px-3.5 py-2.5"
              >
                <Button
                  class="flex-row items-center justify-between gap-2"
                  onPress={() => {
                    props.controller.hapticSelect();
                    store.toggleExpanded(`user-${item().id}`);
                  }}
                >
                  <View class="flex-row items-center gap-1.5">
                    <View class="rounded-md bg-primary/15 px-2 py-0.5">
                      <Text class="font-mono text-xs font-medium text-primary">
                        {action().action}
                      </Text>
                    </View>
                    <If when={action().fields.length > 0}>
                      <Text class="text-[11px] text-muted-foreground">
                        {t("messages.ui_action.params_count", { count: String(action().fields.length) })}
                      </Text>
                    </If>
                  </View>
                  <Icon
                    name={open() ? "chevron-up" : "chevron-down"}
                    size={13}
                    color={token("muted-foreground")}
                  />
                </Button>
                <If when={previewFields().length > 0}>
                  <View class="flex-row flex-wrap gap-1.5">
                    <Each of={previewFields()} key={(field) => field.key}>
                      {(field) => (
                        <View class="max-w-full flex-row items-center gap-1 rounded-lg border border-border/70 bg-background/70 px-2 py-0.5">
                          <Text class="font-mono text-[11px] text-muted-foreground">{`${field().key}:`}</Text>
                          <Text style={{ numberOfLines: 1 }} class="min-w-0 shrink text-xs text-foreground">
                            {field().value || t("messages.ui_action.empty_value")}
                          </Text>
                        </View>
                      )}
                    </Each>
                  </View>
                </If>
                <If when={open()}>
                  <View class="rounded-lg border border-border/70 bg-background/60 p-2">
                    <Text style={{ userSelect: "text" }} class="font-mono text-[11px] leading-4 text-muted-foreground">
                      {action().rawJson}
                    </Text>
                  </View>
                </If>
              </View>
            </View>
          );
        }}
      </If>
      <If when={uiAction() === null}>
      <View class="max-w-[85%] gap-2 rounded-2xl bg-accent px-3.5 py-2.5">
        <If when={(item().imageNums?.length ?? 0) > 0}>
          <View class="flex-row flex-wrap gap-2">
            <Each of={item().imageNums ?? []} key={(num) => String(num)}>
              {(num, index) => (
                <View class="relative h-16 w-16">
                  <SessionImageTile
                    store={store}
                    sessionId={props.sessionId}
                    imageNumber={num()}
                    testID={`mobile-user-image-${num()}`}
                    accessibilityLabel={t("messages.image_label", { index: index() + 1 })}
                    class="h-16 w-16 rounded-xl border border-border"
                    imageClass="h-16 w-16"
                    iconSize={18}
                    onPress={(src) => props.onImage(src, t("messages.image_label", { index: index() + 1 }))}
                  />
                  <View
                    class="absolute -bottom-1 -right-1 h-5 min-w-5 items-center justify-center rounded-full border border-border bg-background px-1"
                    style={{ pointerEvents: "none" }}
                  >
                    <Text class="text-[10px] text-foreground">{index() + 1}</Text>
                  </View>
                </View>
              )}
            </Each>
          </View>
        </If>

        <View class={long() && !open() ? "max-h-28 overflow-hidden" : ""}>
          <Text
            testID={`mobile-user-text-${item().id}`}
            style={{ userSelect: "text" }}
            class="text-sm leading-6 text-foreground"
          >
            <Each of={segments()} key={(seg, idx) => `${seg.type}-${seg.text}-${seg.index ?? idx}`}>
              {(seg) => (
                <>
                  <If when={seg().type === "text"}>
                    <Text>{seg().text}</Text>
                  </If>
                  <If when={seg().type === "skill"}>
                    <View
                      copyText={`/${seg().text}`}
                      class="px-0.5 align-middle"
                    >
                      <View class="flex-row items-center gap-1 rounded-md border border-primary/25 bg-background/70 px-1.5 py-0.5">
                        <Icon name="sparkles" size={11} color={token("primary")} />
                        <Text class="text-xs font-medium text-primary">{seg().text}</Text>
                      </View>
                    </View>
                  </If>
                  <If when={seg().type === "file" || seg().type === "image"}>
                    <View
                      copyText={seg().type === "file" ? `@${seg().text}` : seg().text}
                      class="px-0.5 align-middle"
                    >
                      <View class="flex-row items-center gap-1 rounded bg-background/60 px-1.5 py-0.5">
                        <Icon name={seg().type === "file" ? "file-text" : "image"} size={11} color={token("muted-foreground")} />
                        <Text class="text-xs text-foreground">
                          {seg().type === "file" ? seg().text.split(/[\\/]/).pop() : seg().text}
                        </Text>
                      </View>
                    </View>
                  </If>
                </>
              )}
            </Each>
          </Text>
        </View>

        <If when={long()}>
          <View class="items-center pt-0.5">
            <Button
              class="h-6 w-6 items-center justify-center rounded-full border border-border bg-background"
              onPress={() => {
                props.controller.hapticSelect();
                store.toggleExpanded(`user-${item().id}`);
              }}
            >
              <Icon name={open() ? "chevron-up" : "chevron-down"} size={13} color={token("muted-foreground")} />
            </Button>
          </View>
        </If>
      </View>
      </If>
      <View class="flex-row items-center gap-1.5 pr-1">
        <If when={item().sentAtMs > 0}>
          <Text class="text-[10px] text-muted-foreground">{formatClock(item().sentAtMs)}</Text>
        </If>
        <If when={displayText().length > 0}>
          <Button
            testID={`mobile-copy-user-${item().id}`}
            accessibilityLabel={t("messages.copy_user")}
            class="h-6 w-6 items-center justify-center rounded-md"
            onPress={() => {
              void Clipboard.write({ text: displayText() }).then(() => {
                props.controller.hapticSelect();
                store.markCopied(`user-copy-${item().id}`);
              });
            }}
          >
            <Icon name={copied() ? "check" : "copy"} size={11} color={token(copied() ? "success" : "muted-foreground")} />
          </Button>
        </If>
      </View>
    </View>
  );
}

function MarkdownRow(props: MobileRowContext & { item: Accessor<MarkdownItem> }) {
  const item = () => props.item();
  return (
    <View class="gap-1.5 py-0.5">
      <MarkdownView
        markdown={props.textFor(item())}
        streaming={item().streaming}
        onImagePress={(src, alt) => props.onImage(src, alt)}
      />
      <If when={(item().sources?.length ?? 0) > 0}>
        <View class="flex-row flex-wrap items-center gap-1.5 pt-0.5">
          <Text class="text-xs text-muted-foreground">{t("messages.sources")}</Text>
          <Each of={item().sources ?? []} key={(source) => source.url}>
            {(source) => (
              <Button
                class="rounded-md bg-muted/60 px-2 py-0.5"
                onPress={() => openUrl(source().url.trim())}
              >
                <Text class="text-xs text-info underline">{source().title || source().url}</Text>
              </Button>
            )}
          </Each>
        </View>
      </If>
    </View>
  );
}

function ReasoningRow(props: MobileRowContext & { item: Accessor<MarkdownItem> }) {
  const item = () => props.item();
  const { store } = props.controller;
  const open = () => !props.activityPreview && store.isExpanded(item().id);
  const label = () => item().streaming
    ? t("messages.thinking")
    : item().durationMs != null
      ? formatDuration(item().durationMs!, t("messages.thought_for"))
      : t("messages.thought_process");
  const bodyText = () => {
    const raw = props.textFor(item());
    return raw.length > REASONING_PREVIEW_LIMIT
      ? `${raw.slice(0, REASONING_PREVIEW_LIMIT)}…`
      : raw;
  };

  return (
    <MobileDisclosure
      open={open}
      onToggle={() => {
        if (props.activityPreview) return;
        props.controller.hapticSelect();
        store.toggleExpanded(item().id);
      }}
      testID={`thinking-${item().id}`}
      rail
      content={
        <Scroll class="w-full" style={{ maxHeight: 240 }} bounces={false}>
          <Text style={{ userSelect: "text" }} class="text-xs leading-5 text-muted-foreground">
            {bodyText()}
          </Text>
        </Scroll>
      }
    >
      <View class="w-full min-w-0 flex-row items-center gap-2 py-1">
        <If when={item().streaming}>
          <ActivityOrb variant="solving" size={18} controller={props.controller} />
        </If>
        <If when={!item().streaming}>
          <Icon name="brain" size={15} color={token("muted-foreground")} />
        </If>
        <Text class={item().streaming
          ? "shrink-0 text-[13px] leading-5 text-muted-foreground animate-pulse"
          : "shrink-0 text-[13px] leading-5 text-muted-foreground"}
        >
          {label()}
        </Text>
        <Icon name={open() ? "chevron-down" : "chevron-right"} size={13} color={token("muted-foreground")} />
      </View>
    </MobileDisclosure>
  );
}

function PlanToolRow(props: MobileRowContext & { item: Accessor<ToolItem> }) {
  const item = () => props.item();
  const planText = () => item().output || item().detail || "";
  return (
    <View class="gap-2 rounded-2xl border border-border bg-tool-surface p-3.5">
      <View class="flex-row items-center gap-2">
        <Icon name="list-checks" size={15} color={token("primary")} />
        <Text class="text-xs font-semibold text-foreground">{t("tools.exit_plan")}</Text>
      </View>
      <If when={planText().length > 0}>
        <MarkdownView markdown={planText()} onImagePress={props.onImage} />
      </If>
    </View>
  );
}

function ToolRow(props: MobileRowContext & { item: Accessor<ToolItem> }) {
  const item = () => props.item();
  const { store } = props.controller;
  const running = () => (item().status === "input" || item().status === "running") && !item().approvalPending;
  const summary = () => formatToolSummary(item());
  const streamCounts = computed(
    () => {
      const current = item();
      if (current.edit || !running()) return { additions: 0, deletions: 0 };
      return streamingDiffCounts(current.tool, current.detail);
    },
    { equals: (a, b) => a.additions === b.additions && a.deletions === b.deletions },
  );
  const streamAdditions = () => streamCounts().additions;
  const streamDeletions = () => streamCounts().deletions;
  const streamingPath = computed(() => {
    const current = item();
    if (current.edit || !running()) return "";
    if (current.tool !== "Write" && current.tool !== "Edit" && current.tool !== "ApplyPatch") return "";
    return partialJsonField(current.detail, "path");
  });
  const fileChip = () => {
    if (item().edit) return pathParts(summary());
    if (running() && (item().tool === "Write" || item().tool === "Edit" || item().tool === "ApplyPatch")) {
      const path = streamingPath();
      return path ? pathParts(path) : null;
    }
    return null;
  };

  if (item().tool === "ExitPlanMode") {
    return <PlanToolRow {...props} item={item} />;
  }

  const customRenderer = computed(
    () => {
      const current = item();
      const target = effectiveToolName(current);
      return props.controller.uiExtensions.findToolRenderer(target)
        ?? (target !== current.tool ? props.controller.uiExtensions.findToolRenderer(current.tool) : null);
    },
    {
      equals: (a, b) =>
        a === b || (a !== null && b !== null && a.extensionId === b.extensionId && a.id === b.id),
    },
  );
  const renderDefaultRow = () => (
    <View class="w-full min-w-0">
      <Button
        testID={`mobile-tool-card-${item().id}`}
        class="w-full min-w-0 flex-row items-center gap-2 py-1"
        onPress={() => {
          if (props.activityPreview) return;
          props.controller.hapticSelect();
          props.onSelectTool(item());
        }}
      >
        <If when={running()}>
          <ActivityOrb
            variant={orbVariantForTool(effectiveToolName(item()))}
            size={18}
            controller={props.controller}
          />
        </If>
        <If when={!running()}>
          <Icon
            name={toolIcon(item().tool)}
            size={15}
            color={token("muted-foreground")}
          />
        </If>
        <Text class={running()
          ? "shrink-0 text-[13px] font-medium leading-5 text-muted-foreground animate-pulse"
          : "shrink-0 text-[13px] font-medium leading-5 text-muted-foreground"}
        >
          {toolLabel(item().tool, running())}
        </Text>

        <If when={fileChip() !== null}>
          {() => {
            const chip = fileChip()!;
            return (
              <View class="min-w-0 shrink flex-row items-center gap-1">
                <Text class="shrink-0 text-[13px] leading-5 text-foreground">{chip.name}</Text>
                <If when={Boolean(chip.directory)}>
                  <Text style={{ numberOfLines: 1 }} class="min-w-0 shrink text-[13px] leading-5 text-muted-foreground">
                    {chip.directory}
                  </Text>
                </If>
              </View>
            );
          }}
        </If>

        <If when={fileChip() === null}>
          <Text style={{ numberOfLines: 1 }} class="min-w-0 shrink text-[13px] leading-5 text-muted-foreground">
            {summary()}
          </Text>
        </If>

        <If when={item().tool === "Read" && readLineCount(item().output) > 0}>
          <Text class="shrink-0 text-xs text-muted-foreground">
            {t("tools.lines", { count: readLineCount(item().output) })}
          </Text>
        </If>

        <If when={Boolean(item().edit)}>
          <Text class="shrink-0 font-mono text-xs text-success">+{item().edit!.additions}</Text>
          <Text class="shrink-0 font-mono text-xs text-destructive">-{item().edit!.deletions}</Text>
        </If>

        <If when={!item().edit && running() && streamAdditions() + streamDeletions() > 0}>
          <If when={streamAdditions() > 0}>
            <Text class="shrink-0 font-mono text-xs text-success">+{streamAdditions()}</Text>
          </If>
          <If when={streamDeletions() > 0}>
            <Text class="shrink-0 font-mono text-xs text-destructive">-{streamDeletions()}</Text>
          </If>
        </If>

        <If when={Boolean(item().approvalPending)}>
          <Text class="shrink-0 text-xs text-warning">{t("tools.waiting_approval")}</Text>
        </If>

        <If when={item().status === "error"}>
          <Icon name="x" size={13} color={token("destructive")} />
        </If>

        <Icon name="chevron-right" size={13} color={token("muted-foreground")} />
      </Button>

      <If when={Boolean(item().liveNote) && running()}>
        <View class="flex-row items-center gap-1.5 pl-6 pt-0.5">
          <ActivityOrb variant="working" size={13} controller={props.controller} />
          <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-muted-foreground">
            {item().liveNote}
          </Text>
        </View>
      </If>

      {/* Inline screenshot thumbnails neatly indented under the tool row, matching Desktop */}
      <If when={!props.activityPreview && (item().imageNums?.length ?? 0) > 0}>
        <View class="flex-row flex-wrap gap-2 pl-6 pt-1.5 pb-1">
          <Each of={item().imageNums ?? []} key={(n) => String(n)}>
            {(num, index) => (
              <SessionImageTile
                store={store}
                sessionId={props.sessionId}
                imageNumber={num()}
                accessibilityLabel={t("tools.screenshot_label", { index: index() + 1 })}
                class="h-28 w-44 rounded-xl border border-border"
                imageClass="h-28 w-44"
                iconSize={22}
                onPress={(src) => props.onImage(src, t("tools.screenshot_label", { index: index() + 1 }))}
              />
            )}
          </Each>
        </View>
      </If>
    </View>
  );

  return (
    <>
      <If when={customRenderer()}>
        {(renderer) => {
          const outcome = computed(() => {
            try {
              const current = renderer();
              const rendered = current.render({
                api: props.controller.uiExtensions.apiFor(current.extensionId),
                extensionId: current.extensionId,
                item: () => {
                  const tool = item();
                  return {
                    id: tool.id,
                    tool: tool.tool,
                    summary: tool.summary,
                    detail: tool.detail,
                    output: tool.output,
                    status: tool.status,
                    approvalPending: Boolean(tool.approvalPending),
                    liveNote: tool.liveNote,
                  };
                },
              });
              return { ok: true as const, element: rendered };
            } catch {
              return { ok: false as const, element: null };
            }
          });
          return (
            <ErrorBoundary fallback={() => renderDefaultRow()}>
              <Each of={[outcome()]}>
                {(entry) => {
                  const current = entry();
                  return current.ok && current.element !== null ? current.element : renderDefaultRow();
                }}
              </Each>
            </ErrorBoundary>
          );
        }}
      </If>
      <If when={!customRenderer()}>{renderDefaultRow()}</If>
    </>
  );
}

function NoteRow(props: MobileRowContext & { item: Accessor<NoteItem> }) {
  const item = () => props.item();
  if (item().noteKind === "compacting" || item().noteKind === "compacted" || item().noteKind === "cleared") {
    const label = () => item().noteKind === "compacting"
      ? t("store.compacting")
      : item().noteKind === "cleared"
        ? t("messages.context_cleared")
        : item().usedBefore != null && item().usedAfter != null
          ? t("messages.compacted", { before: formatTokens(item().usedBefore!), after: formatTokens(item().usedAfter!) })
          : t("messages.compacted_plain");
    return (
      <View class="w-full flex-row items-center gap-2.5 py-2">
        <View class="h-px flex-1 bg-border" />
        <Text class={item().noteKind === "compacting" ? "text-xs text-foreground animate-pulse" : "text-xs text-muted-foreground"}>
          {label()}
        </Text>
        <If when={item().noteKind === "compacted" && Boolean(item().summary || item().text)}>
          <Button
            onPress={() => {
              props.controller.hapticSelect();
              props.onOpenSummary(item().summary ?? item().text);
            }}
          >
            <Text class="text-xs font-medium text-info">{t("messages.view_summary")}</Text>
          </Button>
        </If>
        <View class="h-px flex-1 bg-border" />
      </View>
    );
  }
  return (
    <View class="w-full items-center py-1.5">
      <Text style={{ userSelect: "text" }} class={item().error ? "text-center text-xs text-destructive" : "text-center text-xs text-muted-foreground"}>
        {item().error ? `⚠ ${item().text}` : item().text}
      </Text>
    </View>
  );
}

function notificationTitle(notification: SessionNotification): string {
  const first = notification.description
    .split(/\r?\n/)
    .map((line) => line.trim())
    .find(Boolean);
  return first || notification.title;
}

function NotificationRow(props: MobileRowContext & { item: Accessor<NotificationItem> }) {
  const item = () => props.item();
  return (
    <View class="w-full items-end gap-1.5">
      <Each of={item().notifications} key={(n) => n.id}>
        {(notification) => {
          const failed = () =>
            notification().status === "failed"
            || notification().status === "timed_out"
            || notification().status === "lost";
          const statusLine = () => {
            const label = taskStatusLabel(notification().status);
            return notification().duration_ms != null
              ? `${label} · ${formatDuration(notification().duration_ms!)}`
              : label;
          };
          const targetSessionId = () => {
            const src = notification().source;
            if (src.kind === "dispatched_session" || src.kind === "dispatched_session_question") {
              return src.target_session_id;
            }
            return null;
          };
          return (
            <View class="max-w-[90%] gap-1 rounded-2xl border border-border bg-tool-surface px-3.5 py-2.5">
              <View class="flex-row items-center gap-1.5">
                <Icon
                  name={failed() ? "circle-x" : "circle-check"}
                  size={12}
                  color={token(failed() ? "destructive" : "success")}
                />
                <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs font-medium text-foreground">
                  {notificationTitle(notification())}
                </Text>
              </View>
              <Text class={failed() ? "text-[11px] text-destructive" : "text-[11px] text-muted-foreground"}>
                {statusLine()}
              </Text>
              <If when={targetSessionId() !== null && Boolean(props.onOpenSession)}>
                <Button
                  class="mt-1 self-start rounded-full bg-primary px-3 py-1"
                  onPress={() => {
                    const id = targetSessionId();
                    if (id) props.onOpenSession?.(id);
                  }}
                >
                  <Text class="text-xs font-medium text-primary-foreground">
                    {t("messages.notification.open_session")}
                  </Text>
                </Button>
              </If>
            </View>
          );
        }}
      </Each>
    </View>
  );
}

function ExpertRow(props: MobileRowContext & { item: Accessor<ExpertItem> }) {
  const item = () => props.item();
  return (
    <View class="w-full gap-2 rounded-2xl border border-border bg-tool-surface px-3.5 py-3">
      <View class="flex-row items-center gap-2">
        <Icon name="bot" size={14} color={token("primary")} />
        <Text class="text-xs font-semibold text-foreground">{item().botName}</Text>
        <If when={Boolean(item().model)}>
          <Text class="rounded-full bg-muted px-2 py-0.5 font-mono text-[10px] text-muted-foreground">
            {item().model}
          </Text>
        </If>
        <View class="flex-1" />
        <If when={item().sentAtMs > 0}>
          <Text class="text-[11px] text-muted-foreground">{formatClock(item().sentAtMs)}</Text>
        </If>
      </View>
      <MarkdownView markdown={item().text} onImagePress={props.onImage} />
    </View>
  );
}

function ItemMessageRow(props: MobileRowContext & { item: Accessor<ChatItem> }) {
  const item = () => props.item();
  return (
    <View class="w-full min-w-0">
      <If when={item().kind === "user"}>
        <UserRow {...props} item={() => item() as UserItem} />
      </If>
      <If when={item().kind === "reasoning"}>
        <ReasoningRow {...props} item={() => item() as MarkdownItem} />
      </If>
      <If when={item().kind === "markdown"}>
        <MarkdownRow {...props} item={() => item() as MarkdownItem} />
      </If>
      <If when={item().kind === "tool"}>
        <ToolRow {...props} item={() => item() as ToolItem} />
      </If>
      <If when={item().kind === "note"}>
        <NoteRow {...props} item={() => item() as NoteItem} />
      </If>
      <If when={item().kind === "notification"}>
        <NotificationRow {...props} item={() => item() as NotificationItem} />
      </If>
      <If when={item().kind === "expert"}>
        <ExpertRow {...props} item={() => item() as ExpertItem} />
      </If>
    </View>
  );
}

function ActivityRow(props: MobileRowContext & { row: Accessor<Extract<ConversationRow, { type: "activity" }>> }) {
  const row = () => props.row();
  const { store } = props.controller;
  const open = () => store.isExpanded(row().id);
  const active = () => activeActivityPreviewItem(row().items);
  const toolCount = () => activityToolCount(row().items);
  const preview = () => open() ? undefined : active();

  return (
    <MobileDisclosure
      open={open}
      onToggle={() => {
        props.controller.hapticSelect();
        store.toggleExpanded(row().id);
      }}
      testID={row().id}
      contentTestID={`${row().id}-content`}
      rail
      content={
        <Scroll class="w-full" style={{ maxHeight: ACTIVITY_MAX_HEIGHT }} bounces={false}>
          <List<ChatItem>
            viewport="parent"
            class="w-full"
            contentClass="gap-1.5 pr-1"
            each={row().items}
            keyExtractor={(item) => item.id}
            estimatedItemSize={28}
          >
            {(item) => <ItemMessageRow {...props} item={item} />}
          </List>
        </Scroll>
      }
    >
      <If
        when={preview() !== undefined}
        else={
          <View class="w-full min-w-0 flex-row items-center gap-2 py-1">
            <Icon name="list-collapse" size={15} color={token("muted-foreground")} />
            <Text style={{ numberOfLines: 1 }} class="min-w-0 shrink text-[13px] leading-5 text-muted-foreground">
              {activitySummary(row().items)}
            </Text>
            <Icon name={open() ? "chevron-down" : "chevron-right"} size={13} color={token("muted-foreground")} />
          </View>
        }
      >
        <View class="w-full min-w-0 flex-row items-center gap-2" style={{ pointerEvents: "none" }}>
          <View class="min-w-0 flex-1">
            <ItemMessageRow {...props} item={() => preview()!} activityPreview />
          </View>
          <If when={preview()?.kind === "tool" && toolCount() > 1}>
            <Text
              testID={`${row().id}-call-count`}
              class="shrink-0 rounded-full bg-muted/70 px-2 py-0.5 text-[11px] text-muted-foreground"
            >
              {tCount("messages.activity.calls_in_group", toolCount())}
            </Text>
          </If>
        </View>
      </If>
    </MobileDisclosure>
  );
}

function WorkRow(props: MobileRowContext & { row: Accessor<Extract<ConversationRow, { type: "work" }>> }) {
  const row = () => props.row();
  const turn = () => row().turn;
  const { store } = props.controller;
  const open = () => store.isTurnExpanded(turn().id);
  const grouped = computed(() => groupConversationActivity(row().items));

  return (
    <MobileDisclosure
      open={open}
      onToggle={() => {
        props.controller.hapticSelect();
        store.toggleTurnExpanded(turn().id);
      }}
      testID={`work-${turn().id}`}
      contentTestID={`work-${turn().id}-content`}
      rail
      content={
        <List
          viewport="parent"
          class="w-full"
          contentClass="gap-1.5"
          each={grouped()}
          keyExtractor={(child) => child.id}
          estimatedItemSize={30}
        >
          {(child) => (
            <If
              when={child().type === "activity"}
              else={<ItemMessageRow {...props} item={() => (child() as Extract<ConversationRow, { type: "item" }>).item} />}
            >
              <ActivityRow {...props} row={() => child() as Extract<ConversationRow, { type: "activity" }>} />
            </If>
          )}
        </List>
      }
    >
      <View class="flex-row items-center gap-1.5 self-start py-1">
        <Text class="text-[13px] leading-5 text-muted-foreground">
          {turn().status === "stopped"
            ? t("turn.stopped")
            : (turnDurationMs(turn()) ?? 0) > 0
              ? formatDuration(turnDurationMs(turn())!, t("turn.worked_for"))
              : t("turn.processed")}
        </Text>
        <Icon name={open() ? "chevron-down" : "chevron-right"} size={13} color={token("muted-foreground")} />
      </View>
    </MobileDisclosure>
  );
}

function TurnChangesRow(props: { controller: MobileAppController; turn: Accessor<TurnState> }) {
  const turn = () => props.turn();
  const { store } = props.controller;
  const open = () => store.isExpanded(`turn-changes-${turn().id}`);
  const totals = () => changeTotals(turn().changes);
  const visible = () => open() ? turn().changes : turn().changes.slice(0, 3);

  return (
    <View class="overflow-hidden rounded-xl border border-border bg-tool-surface">
      <View class="flex-row items-center gap-2 px-3 py-2">
        <Icon name="file-pen" size={14} color={token("muted-foreground")} />
        <Text class="flex-1 text-xs font-medium text-muted-foreground">
          {t("turn.files_changed", { count: turn().changes.length })}
        </Text>
        <Text class="font-mono text-xs text-success">+{totals().additions}</Text>
        <Text class="font-mono text-xs text-destructive">-{totals().deletions}</Text>
      </View>
      <View class="border-t border-border py-1">
        <Each of={visible()} key={(c) => c.path}>
          {(change) => (
            <View class="flex-row items-center gap-2 px-3 py-1">
              <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 font-mono text-xs text-foreground">
                {change().path}
              </Text>
              <Text class="font-mono text-xs text-success">+{change().additions}</Text>
              <Text class="font-mono text-xs text-destructive">-{change().deletions}</Text>
            </View>
          )}
        </Each>
      </View>
      <If when={turn().changes.length > 3}>
        <Button
          class="flex-row items-center justify-center gap-1 border-t border-border py-1.5"
          onPress={() => {
            props.controller.hapticSelect();
            store.toggleExpanded(`turn-changes-${turn().id}`);
          }}
        >
          <Text class="text-xs text-muted-foreground">
            {open() ? t("common.collapse") : t("turn.more_files", { count: turn().changes.length - 3 })}
          </Text>
          <Icon name={open() ? "chevron-up" : "chevron-down"} size={12} color={token("muted-foreground")} />
        </Button>
      </If>
    </View>
  );
}

function TurnActionsRow(props: {
  controller: MobileAppController;
  turn: Accessor<TurnState>;
  markdownText: Accessor<string>;
}) {
  const turn = () => props.turn();
  const { store } = props.controller;
  const stats = () => turn().stats;
  const copied = () => Boolean(store.copiedItems()[`turn-copy-${turn().id}`]);

  return (
    <View class="gap-1.5 pt-0.5">
      <If when={turn().finishReason === "length" || turn().finishReason === "content_filter"}>
        <View class="flex-row items-center gap-1">
          <Icon name="shield-alert" size={12} color={token("warning")} />
          <Text class="text-xs text-warning">
            {t(turn().finishReason === "length" ? "turn.truncated" : "turn.filtered")}
          </Text>
        </View>
      </If>
      <View class="flex-row flex-wrap items-center gap-2.5">
        <If when={props.markdownText().length > 0}>
          <Button
            testID={`mobile-copy-turn-${turn().id}`}
            accessibilityLabel={t("turn.copy_answer")}
            class="h-7 w-7 items-center justify-center rounded-lg"
            onPress={() => {
              void Clipboard.write({ text: props.markdownText() }).then(() => {
                props.controller.hapticSelect();
                store.markCopied(`turn-copy-${turn().id}`);
              });
            }}
          >
            <Icon name={copied() ? "check" : "copy"} size={13} color={token(copied() ? "success" : "muted-foreground")} />
          </Button>
        </If>
        <Button
          testID={`mobile-fork-turn-${turn().id}`}
          accessibilityLabel={t("turn.fork")}
          class="h-7 w-7 items-center justify-center rounded-lg"
          onPress={() => {
            props.controller.hapticSelect();
            store.forkTurn(turn().id);
          }}
        >
          <Icon name="git-fork" size={13} color={token("muted-foreground")} />
        </Button>
        <If when={stats() !== undefined}>
          {() => {
            const s = stats()!;
            const speed = turnSpeed(s);
            const total = s.input + s.cache_read + s.output;
            return (
              <View class="flex-row items-center gap-2">
                <If when={speed !== null}>
                  <Text class="font-mono text-[11px] text-muted-foreground">
                    {`${speed!.toFixed(0)} tok/s`}
                  </Text>
                </If>
                <If when={total > 0}>
                  <Text class="font-mono text-[11px] text-muted-foreground">
                    {`${formatTokens(total)} tok`}
                  </Text>
                </If>
                <If when={s.ended_at_ms > 0}>
                  <Text class="text-[11px] text-muted-foreground">{formatClock(s.ended_at_ms)}</Text>
                </If>
              </View>
            );
          }}
        </If>
        <If when={!stats() && Boolean(turn().durationMs)}>
          <Text class="text-[11px] text-muted-foreground">
            {t("turn.finished", { duration: formatCompactDuration(turn().durationMs!) })}
          </Text>
        </If>
      </View>
    </View>
  );
}

export function MobileConversationRow(props: MobileRowContext & { row: Accessor<ConversationRow> }) {
  const row = () => props.row();
  return (
    <View class="w-full px-4 py-1.5">
      <If when={row().type === "item"}>
        <ItemMessageRow {...props} item={() => (row() as Extract<ConversationRow, { type: "item" }>).item} />
      </If>
      <If when={row().type === "activity"}>
        <ActivityRow {...props} row={() => row() as Extract<ConversationRow, { type: "activity" }>} />
      </If>
      <If when={row().type === "work"}>
        <WorkRow {...props} row={() => row() as Extract<ConversationRow, { type: "work" }>} />
      </If>
      <If when={row().type === "changes"}>
        <TurnChangesRow controller={props.controller} turn={() => (row() as Extract<ConversationRow, { type: "changes" }>).turn} />
      </If>
      <If when={row().type === "actions"}>
        <TurnActionsRow
          controller={props.controller}
          turn={() => (row() as Extract<ConversationRow, { type: "actions" }>).turn}
          markdownText={() => (row() as Extract<ConversationRow, { type: "actions" }>).markdown.map((m) => m.text).join("\n\n")}
        />
      </If>
    </View>
  );
}

export function MobileConversationTail(props: {
  controller: MobileAppController;
  sessionId: string;
}) {
  const { store } = props.controller;
  const running = () => Boolean(store.running()[props.sessionId]);
  const turn = () => (store.turns()[props.sessionId] ?? []).findLast((candidate) => candidate.status === "running");
  const retry = () => store.retrying()[props.sessionId] ?? null;
  const hook = () => store.hookRunning()[props.sessionId] ?? null;
  const expertStream = () => store.expertStreams()[props.sessionId] ?? null;
  const activeOrbVariant = () => orbVariantForActiveTurn(store.items()[props.sessionId] ?? []);
  const now = linkedSignal(() => {
    void running();
    void retry();
    void hook();
    return Date.now();
  });

  effect(() => {
    if (!running() && !retry() && !hook()) return;
    const timer = setInterval(() => now.set(Date.now()), retry() ? 250 : 1000);
    return () => clearInterval(timer);
  });

  const retryText = () => {
    const status = retry();
    if (!status) return "";
    const reason = Object.keys(status.reason)[0] ?? "Network";
    const label = t(
      reason === "RateLimit"
        ? "messages.retry.rate_limit"
        : reason === "Server"
          ? "messages.retry.server"
          : reason === "EmptyCompletion"
            ? "messages.retry.empty_completion"
            : "messages.retry.network",
    );
    const remainingMs = status.retrying_now || status.delay_ms <= 0
      ? 0
      : Math.max(0, status.delay_ms - Math.max(0, now() - (status.started_at_ms ?? now())));
    const secs = Math.ceil(remainingMs / 1000);
    if (secs <= 0) {
      return `${t("messages.retry.in_progress", { attempt: status.attempt, max: status.max_attempts })} · ${label}`;
    }
    return `${t("messages.retry.progress", { attempt: status.attempt, max: status.max_attempts })}${t("messages.retry.wait", { secs })} · ${label}`;
  };

  return (
    <View class="w-full gap-2.5 px-4 pb-3 pt-1">
      <If when={expertStream() !== null}>
        {() => {
          const stream = expertStream()!;
          return (
            <View class="gap-2 rounded-2xl border border-border bg-tool-surface px-3.5 py-3">
              <View class="flex-row items-center gap-2">
                <Icon name="bot" size={14} color={token("primary")} />
                <Text class="text-xs font-semibold text-foreground">{stream.bot_name}</Text>
                <ActivityOrb
                  variant={stream.text.trim().length > 0 ? "composing" : "solving"}
                  size={14}
                  controller={props.controller}
                />
                <If when={Boolean(stream.tool_status)}>
                  <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-[11px] text-muted-foreground">
                    {stream.tool_status!}
                  </Text>
                </If>
                <If when={!stream.tool_status}>
                  <View class="flex-1" />
                </If>
                <If when={Boolean(stream.expert_session_id)}>
                  <Button
                    testID="mobile-expert-stop"
                    accessibilityLabel={t("mobile.chat.stop")}
                    class="h-6 w-6 items-center justify-center rounded-full border border-border"
                    onPress={() => void store.cancelProjectExpert(props.sessionId)}
                  >
                    <View class="h-2 w-2 rounded-[2px] bg-foreground" />
                  </Button>
                </If>
              </View>
              <If when={stream.text.trim().length > 0}>
                <MarkdownView markdown={stream.text} streaming />
              </If>
            </View>
          );
        }}
      </If>

      <If when={running() && !retry()}>
        <View class="flex-row items-center gap-2 py-0.5">
          <ActivityOrb variant={activeOrbVariant()} size={18} controller={props.controller} />
          <Text class="text-[13px] leading-5 text-muted-foreground animate-pulse">
            {formatDuration(turn() ? Math.max(0, now() - turn()!.startedAt) : 0, t("messages.working_for"))}
          </Text>
        </View>
      </If>

      <If when={retry() !== null}>
        <View class="flex-row items-center gap-2 py-0.5">
          <ActivityOrb variant="connecting" size={14} controller={props.controller} />
          <Button
            class="rounded-full border border-border px-2.5 py-0.5"
            onPress={() => store.retryNow()}
          >
            <Text class="text-xs text-foreground">{t("messages.retry_now")}</Text>
          </Button>
          <Text class="min-w-0 flex-1 text-xs text-muted-foreground">{retryText()}</Text>
        </View>
      </If>

      <If when={hook() !== null}>
        <View class="flex-row items-center gap-2 py-0.5">
          <ActivityOrb variant="connecting" size={14} controller={props.controller} />
          <Text class="text-xs text-muted-foreground">
            {t("messages.hook_running", { event: hook()!.event, label: hook()!.label })}
          </Text>
        </View>
      </If>
    </View>
  );
}
