import { Accessor, Clipboard, computed, List, Text, token, View } from "nsh";
import { Button, ContextMenu, DiffView, MenuItem, TextView, Tooltip } from "nsh/base";
import { openLocalPath, revealLocalPath } from "../desktop-paths";
import { POPUP_MOTION_CLASS, popupGlassProps } from "../ui/glass";
import { t } from "../i18n";
import type { AgentCard, ToolItem } from "../protocol";
import { toggleExpanded, type UiContext } from "../ui-context";
import {
  effectiveToolName,
  isExecTool,
  isTaskTool,
  orbVariantForTool,
  parseMemorySearch,
  parseMemoryUpdate,
  parseReadOutput,
  parseSearchOutput,
  parseTaskTool,
  partialJsonField,
  pathParts,
  readFirstLine,
  readLineCount,
  streamingDiffCounts,
  streamingDiffRows,
  streamingToolInputPreview,
  toolIcon,
  toolLabel,
} from "../conversation";
import { ActivityOrb } from "./activity-orb";
import { Disclosure, DisclosureTrigger } from "./disclosure";
import { ExtensionBoundary } from "./extension-boundary";
import { Icon } from "./icon";
import { SessionImageTile } from "./session-image";
import { CodeView, type CodeViewLine } from "./code-view";
import { ShimmerText } from "./shimmer-text";

type ToolContext = UiContext & {
  activityPreview?: boolean;
  onImage?: (source: string, label: string) => void;
};

function copyText(props: UiContext, id: string, text: string): void {
  void Clipboard.writeText(text).then(() => props.store.markCopied(id));
}

export function CodeCard(props: UiContext & {
  id: string;
  title: string;
  code: () => string;
  lines?: () => CodeViewLine[];
  language: string;
  lineNumbers?: boolean;
  maxHeight?: number;
  fill?: boolean;
  error?: boolean;
}) {
  const wrap = () => props.store.isExpanded(`wrap-${props.id}`);
  return (
    <View class={`overflow-hidden rounded-xl border border-border bg-tool-surface ${props.fill ? "min-h-0 flex-1" : ""}`}>
      <View class="h-6 shrink-0 flex-row items-center gap-2 border-b border-border px-3">
        <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-muted-foreground">{props.title}</Text>
        <Button
          testID={`wrap-${props.id}`}
          accessibilityLabel={t(wrap() ? "tools.wrap_off" : "tools.wrap_on")}
          class="h-5 w-5 items-center justify-center rounded hover:bg-accent"
          onPress={() => toggleExpanded(props, `wrap-${props.id}`)}
        >
          <Icon name="text-wrap" size={12} color={token(wrap() ? "foreground" : "muted-foreground")} />
        </Button>
        <Button
          testID={`copy-${props.id}`}
          accessibilityLabel={t("tools.copy_code")}
          class="h-5 w-5 items-center justify-center rounded hover:bg-accent"
          onPress={() => copyText(props, `copy-${props.id}`, props.code())}
        >
          <Icon
            name={props.store.copiedItems()[`copy-${props.id}`] ? "check" : "copy"}
            size={12}
            color={token(props.store.copiedItems()[`copy-${props.id}`] ? "success" : "muted-foreground")}
          />
        </Button>
      </View>
      <CodeView
        testID={`code-${props.id}`}
        code={props.code}
        lines={props.lines}
        language={props.language}
        wrap={wrap}
        lineNumbers={props.lineNumbers}
        maxHeight={props.maxHeight}
        fill={props.fill}
        error={props.error}
      />
    </View>
  );
}

function ReadBody(props: UiContext & { item: Accessor<ToolItem> }) {
  const parsed = () => parseReadOutput(props.item().output);
  const firstLine = () => props.item().output.split("\n")[0] ?? "";
  return (
    <View class="gap-2">
      <If when={parsed()}>
        {(value) => {
          const start = readFirstLine(firstLine());
          return (
            <CodeCard
              {...props}
              id={props.item().id}
              title={`${pathParts(props.item().summary).name} · ${t("tools.lines", { count: value().lines.length })}${start && start > 1 ? t("tools.from_line", { line: start }) : ""}`}
              code={() => [...value().lines.map((line) => line.text), ...value().notes].join("\n")}
              lines={() => [
                ...value().lines.map((line) => ({ number: line.number, text: line.text })),
                ...value().notes.map((text) => ({ text })),
              ]}
              language={props.item().summary}
              lineNumbers
              maxHeight={320}
            />
          );
        }}
      </If>
      <If when={!parsed()}><GenericBody {...props} /></If>
    </View>
  );
}

function BashBody(props: UiContext & { item: Accessor<ToolItem> }) {
  return (
    <View class="gap-2">
      <CodeCard
        {...props}
        id={`${props.item().id}-command`}
        title={t("tools.command")}
        code={() => props.item().summary || props.item().detail}
        language="bash"
        maxHeight={160}
      />
      <CodeCard
        {...props}
        id={`${props.item().id}-output`}
        title={t("tools.output")}
        code={() => props.item().output || (
          props.item().status === "stopped"
            ? t("tools.stopped")
            : props.item().status === "running"
              ? t("tools.running")
              : t("tools.no_output")
        )}
        language="text"
        maxHeight={320}
        error={props.item().status === "error"}
      />
    </View>
  );
}

function SearchBody(props: UiContext & { item: Accessor<ToolItem> }) {
  const results = () => parseSearchOutput(props.item().tool, props.item().output);
  return (
    <View>
      <If when={results()}>
        {(value) => (
          <View class="max-h-60 overflow-hidden rounded-xl border border-border bg-tool-surface">
            <View style={{ height: Math.max(24, Math.min(value().rows.slice(0, 400).length * 24 + value().notes.length * 20, 240)) }}>
              <List
                class="h-full"
                contentClass="p-1"
                each={value().rows.slice(0, 400)}
                keyExtractor={(row, index) => `${row.path}:${row.line ?? 0}:${index}`}
                estimatedItemSize={24}
                footer={value().notes.length > 0 ? (
                  <View class="gap-0.5 px-2 py-1">
                    <Each of={value().notes} key={(note) => note}>
                      {(note) => <Text class="text-xs text-muted-foreground">{note()}</Text>}
                    </Each>
                  </View>
                ) : undefined}
              >
                {(row) => (
                  <Button
                    class="group flex-row items-center gap-2 rounded px-2 py-0.5"
                    onPress={() => props.store.openFile(row().path, row().line)}
                  >
                    <Text style={{ numberOfLines: 1 }} class="w-56 shrink-0 text-left font-mono text-xs text-foreground group-hover:text-info">
                      {row().path}{row().line ? `:${row().line}` : ""}
                    </Text>
                    <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-left font-mono text-xs text-foreground">
                      {row().content ?? ""}
                    </Text>
                  </Button>
                )}
              </List>
            </View>
          </View>
        )}
      </If>
      <If when={!results()}><GenericBody {...props} /></If>
    </View>
  );
}

function GenericBody(props: UiContext & { item: Accessor<ToolItem> }) {
  const item = () => props.item();
  const showInput = () => item().status === "input" || item().detail.includes("\n") || item().detail.length > 80;
  const code = () => [showInput() ? item().detail : "", item().output].filter(Boolean).join("\n");
  return (
    <View class="max-h-60 overflow-hidden rounded-xl border border-border bg-tool-surface">
      <If when={code()}>
        <CodeView
          code={code}
          language="text"
          wrap={() => false}
          maxHeight={240}
          error={item().status === "error"}
        />
      </If>
      <If when={!code() && item().status !== "input" && item().status !== "running"}>
        <Text class="px-3 py-2 font-mono text-xs text-muted-foreground">
          {item().status === "stopped" ? t("tools.stopped") : t("tools.no_output")}
        </Text>
      </If>
    </View>
  );
}

type StreamingDiffListRow = { kind: "added" | "deleted"; text: string; id: number };

function StreamingDiffBody(props: UiContext & { item: Accessor<ToolItem> }) {
  let previousRows: StreamingDiffListRow[] = [];
  const rows = computed((): StreamingDiffListRow[] => {
    const next = streamingDiffRows(props.item().tool, props.item().detail);
    const reused: StreamingDiffListRow[] = new Array(next.length);
    for (let index = 0; index < next.length; index += 1) {
      const prev = previousRows[index];
      const row = next[index];
      if (prev && prev.kind === row.kind && prev.text === row.text) {
        reused[index] = prev;
      } else {
        reused[index] = { kind: row.kind, text: row.text, id: index };
      }
    }
    previousRows = reused;
    return reused;
  });
  return (
    <View class="max-h-60 overflow-hidden rounded-xl border border-border bg-tool-surface">
      <View style={{ height: Math.max(24, Math.min(rows().length * 24 + 16, 240)) }}>
        <List
          class="h-full"
          contentClass="p-2"
          each={rows()}
          keyExtractor={(row) => String(row.id)}
          estimatedItemSize={24}
        >
          {(row) => (
            <View class={row().kind === "added" ? "border-l-2 border-success bg-diff-added px-2 py-0.5" : "border-l-2 border-destructive bg-diff-deleted px-2 py-0.5"}>
              <Text style={{ userSelect: "text" }} class="font-mono text-xs leading-5 text-foreground">{row().text || " "}</Text>
            </View>
          )}
        </List>
      </View>
    </View>
  );
}

function formatMemoryBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  return `${(bytes / 1024).toFixed(1)} KiB`;
}

function memoryActionLabel(action?: string): string {
  switch (action) {
    case "append": return t("tools.memory.action.append");
    case "replace": return t("tools.memory.action.replace");
    case "supersede": return t("tools.memory.action.supersede");
    case "remove": return t("tools.memory.action.remove");
    case "forget": return t("tools.memory.action.forget");
    default: return action || t("tools.memory_update");
  }
}

function memoryScopeLabel(scope?: string): string {
  switch (scope) {
    case "bot": return t("tools.memory.scope.bot");
    case "shared": return t("tools.memory.scope.shared");
    case "workspace": return t("tools.memory.scope.workspace");
    default: return t("tools.memory.scope.all");
  }
}

export function MemoryToolBody(props: UiContext & {
  id: string;
  tool: string;
  detail: () => string;
  output: () => string;
  error?: boolean;
  botId?: string | null;
  channelId?: string | null;
}) {
  const isUpdate = () => props.tool === "MemoryUpdate";
  const updateInfo = () => (isUpdate() ? parseMemoryUpdate(props.detail(), props.output()) : null);
  const searchInfo = () => (!isUpdate() ? parseMemorySearch(props.detail(), props.output()) : null);

  const resolvedBotId = () => {
    if (props.botId) return props.botId;
    const currentSid = props.store.current();
    const sessionBot = currentSid
      ? props.store.sessions().find((s) => s.id === currentSid)?.bot_id
      : null;
    return sessionBot ?? props.store.heroBotId();
  };

  const canOpenPanel = () => {
    const scope = isUpdate() ? updateInfo()?.scope : searchInfo()?.scope;
    if (scope === "shared") return Boolean(props.channelId ?? props.store.activeTeamChannelId());
    if (scope === "bot" || scope === "all" || !scope) return Boolean(resolvedBotId());
    return false;
  };

  const openMemoryPanel = () => {
    const scope = isUpdate() ? updateInfo()?.scope : searchInfo()?.scope;
    const targetFile = isUpdate() ? updateInfo()?.file : searchInfo()?.file;
    if (scope === "shared") {
      const cid = props.channelId ?? props.store.activeTeamChannelId();
      if (cid) props.store.openTeamPanel(cid, "memory", targetFile);
      return;
    }
    const bid = resolvedBotId();
    if (bid) props.store.openBotInspector(bid, "memory", targetFile);
  };

  return (
    <View testID={`memory-card-${props.id}`} class="gap-2 rounded-xl border border-border bg-tool-surface p-3">
      <If when={updateInfo()}>
        {(info) => (
          <>
            <View class="flex-row flex-wrap items-center justify-between gap-2">
              <View class="min-w-0 flex-1 flex-row flex-wrap items-center gap-1.5">
                <If when={Boolean(info().scope)}>
                  <Text class="rounded bg-primary/15 px-1.5 py-0.5 text-[11px] font-medium text-primary">
                    {memoryScopeLabel(info().scope)}
                  </Text>
                </If>
                <Text class="rounded bg-muted px-1.5 py-0.5 text-[11px] font-medium text-foreground">
                  {memoryActionLabel(info().action)}
                </Text>
                <If when={Boolean(info().file)}>
                  <Text class="rounded border border-border bg-background px-1.5 py-0.5 font-mono text-[11px] text-foreground">
                    {info().file}
                  </Text>
                </If>
                <If when={Boolean(info().until)}>
                  <Text class="text-[11px] text-muted-foreground">
                    {t("tools.memory.until", { date: info().until! })}
                  </Text>
                </If>
              </View>
              <If when={canOpenPanel()}>
                <Button
                  testID={`memory-open-panel-${props.id}`}
                  class="shrink-0 flex-row items-center gap-1 rounded-(--radius) border border-border bg-background px-2 py-1 hover:bg-accent"
                  onPress={openMemoryPanel}
                >
                  <Icon name="book-open" size={11} color={token("primary")} />
                  <Text class="text-[11px] font-medium text-foreground">{t("tools.memory.open_panel")}</Text>
                </Button>
              </If>
            </View>
            <If when={Boolean(info().oldText)}>
              <View class="rounded-lg border border-destructive/25 bg-destructive/5 px-2.5 py-1.5">
                <Text style={{ userSelect: "text" }} class="font-mono text-xs leading-5 text-destructive">
                  {`- ${info().oldText}`}
                </Text>
              </View>
            </If>
            <If when={Boolean(info().text)}>
              <View class="rounded-lg border border-border/80 bg-background/70 px-2.5 py-1.5">
                <Text style={{ userSelect: "text" }} class="text-xs leading-5 text-foreground">
                  {info().text}
                </Text>
              </View>
            </If>
            <View class="flex-row flex-wrap items-center gap-2">
              <If when={info().redactedCount > 0}>
                <Text class="rounded bg-warning/15 px-1.5 py-0.5 text-[10px] font-medium text-warning">
                  {t("tools.memory.redacted", { count: info().redactedCount })}
                </Text>
              </If>
              <If when={info().archivedEntries > 0}>
                <Text class="rounded bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
                  {t("tools.memory.archived", { count: info().archivedEntries })}
                </Text>
              </If>
              <If when={info().removedCount > 0}>
                <Text class="rounded bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
                  {t("tools.memory.removed", { count: info().removedCount })}
                </Text>
              </If>
              <If when={Boolean(info().budget)}>
                <Text class="text-[11px] text-muted-foreground">
                  {t("bot.inspector.memory.budget", {
                    lines: info().budget!.lines,
                    maxLines: info().budget!.max_lines,
                    size: formatMemoryBytes(info().budget!.bytes),
                    maxSize: formatMemoryBytes(info().budget!.max_bytes),
                  })}
                </Text>
              </If>
            </View>
          </>
        )}
      </If>
      <If when={searchInfo()}>
        {(info) => (
          <>
            <View class="flex-row flex-wrap items-center justify-between gap-2">
              <View class="min-w-0 flex-1 flex-row flex-wrap items-center gap-1.5">
                <Text class="rounded bg-primary/15 px-1.5 py-0.5 text-[11px] font-medium text-primary">
                  {memoryScopeLabel(info().scope)}
                </Text>
                <If when={Boolean(info().query)}>
                  <Text class="font-mono text-xs text-foreground">{info().query}</Text>
                </If>
                <If when={Boolean(info().file)}>
                  <Text class="rounded border border-border bg-background px-1.5 py-0.5 font-mono text-[11px] text-foreground">
                    {info().file}
                  </Text>
                </If>
                <If when={info().hitCount > 0}>
                  <Text class="text-[11px] text-muted-foreground">
                    {t("tools.memory.hits", { count: info().hitCount })}
                  </Text>
                </If>
                <If when={info().hitCount === 0 && info().fileCount > 0}>
                  <Text class="text-[11px] text-muted-foreground">
                    {t("tools.memory.files_count", { count: info().fileCount })}
                  </Text>
                </If>
              </View>
              <If when={canOpenPanel()}>
                <Button
                  testID={`memory-open-panel-${props.id}`}
                  class="shrink-0 flex-row items-center gap-1 rounded-(--radius) border border-border bg-background px-2 py-1 hover:bg-accent"
                  onPress={openMemoryPanel}
                >
                  <Icon name="book-open" size={11} color={token("primary")} />
                  <Text class="text-[11px] font-medium text-foreground">{t("tools.memory.open_panel")}</Text>
                </Button>
              </If>
            </View>
            <If when={info().snippets.length > 0}>
              <View class="gap-1.5">
                <Each of={info().snippets.slice(0, 6)} key={(s, i) => `${s.scope ?? ""}:${s.file}:${i}`}>
                  {(snippet) => (
                    <View class="gap-0.5 rounded-lg border border-border/70 bg-background/60 px-2.5 py-1.5">
                      <View class="flex-row items-center gap-1.5">
                        <Text class="font-mono text-[11px] font-medium text-foreground">{snippet().file}</Text>
                        <If when={Boolean(snippet().scope)}>
                          <Text class="text-[10px] text-muted-foreground">{memoryScopeLabel(snippet().scope)}</Text>
                        </If>
                      </View>
                      <If when={snippet().preview.trim().length > 0}>
                        <Text style={{ numberOfLines: 2, userSelect: "text" }} class="text-xs text-muted-foreground">
                          {snippet().preview}
                        </Text>
                      </If>
                    </View>
                  )}
                </Each>
              </View>
            </If>
          </>
        )}
      </If>
      <If when={(isUpdate() && updateInfo() === null) || (!isUpdate() && searchInfo() === null)}>
        <Text
          style={{ userSelect: "text" }}
          class={props.error ? "font-mono text-xs text-destructive" : "font-mono text-xs text-muted-foreground"}
        >
          {props.output() || props.detail() || t("tools.no_output")}
        </Text>
      </If>
    </View>
  );
}

function teamTaskStatusText(status: string): string {
  switch (status) {
    case "todo": return t("task.status.todo");
    case "in_progress": return t("task.status.in_progress");
    case "in_review": return t("task.status.in_review");
    case "blocked": return t("task.status.blocked");
    case "done": return t("task.status.done");
    case "cancelled": return t("task.status.cancelled");
    default: return status;
  }
}

function teamTaskStatusBadgeClass(status: string): string {
  switch (status) {
    case "done": return "border-success/35 bg-success/10 text-success";
    case "in_review": return "border-warning/40 bg-warning/15 text-warning";
    case "in_progress": return "border-primary/40 bg-primary/15 text-primary";
    case "blocked": return "border-destructive/40 bg-destructive/10 text-destructive";
    default: return "border-border/70 bg-muted/60 text-muted-foreground";
  }
}

export function TeamTaskToolBody(props: UiContext & {
  id: string;
  tool: string;
  detail: () => string;
  output: () => string;
  error?: boolean;
  channelId?: string | null;
}) {
  const info = () => parseTaskTool(props.tool, props.detail(), props.output());
  const targetChannelId = () => info()?.channelId ?? props.channelId ?? props.store.activeTeamChannelId();
  const unlockedSummary = () => {
    const list = info()?.unlocked ?? [];
    if (list.length === 0) return "";
    return list
      .map((entry) => {
        const ref = entry.number > 0 ? `#${entry.number}` : entry.taskId;
        return entry.title ? `${ref} ${entry.title}` : ref;
      })
      .join(", ");
  };

  return (
    <View testID={`team-task-card-${props.id}`} class="gap-2 rounded-xl border border-border bg-tool-surface p-3">
      <If when={info()}>
        {(parsed) => (
          <>
            <View class="flex-row flex-wrap items-center justify-between gap-2">
              <View class="min-w-0 flex-1 flex-row flex-wrap items-center gap-1.5">
                <If when={Boolean(parsed().task)}>
                  <If when={(parsed().task?.number ?? 0) > 0}>
                    <Text class="rounded bg-primary/15 px-1.5 py-0.5 font-mono text-[11px] font-semibold text-primary">
                      {`#${parsed().task!.number}`}
                    </Text>
                  </If>
                  <If when={Boolean(parsed().task?.status)}>
                    <Text class={`rounded-full border px-1.5 py-0.5 text-[10px] font-medium ${teamTaskStatusBadgeClass(parsed().task!.status)}`}>
                      {teamTaskStatusText(parsed().task!.status)}
                    </Text>
                  </If>
                  <If when={Boolean(parsed().task?.title)}>
                    <Text class="text-xs font-medium text-foreground">
                      {parsed().task!.title}
                    </Text>
                  </If>
                  <If when={Boolean(parsed().task?.assignee)}>
                    <Text class="text-[11px] text-muted-foreground">
                      {`@${parsed().task!.assignee}`}
                    </Text>
                  </If>
                </If>
                <If when={!parsed().task && parsed().action === "list"}>
                  <Text class="text-xs font-medium text-foreground">
                    {t("tools.task.count", { count: parsed().tasks.length })}
                  </Text>
                </If>
              </View>
              <If when={Boolean(targetChannelId())}>
                <Button
                  testID={`team-task-open-board-${props.id}`}
                  class="shrink-0 flex-row items-center gap-1 rounded-(--radius) border border-border bg-background px-2 py-1 hover:bg-accent"
                  onPress={() => {
                    const cid = targetChannelId();
                    if (cid) props.store.openTeamPanel(cid, "board");
                  }}
                >
                  <Icon name="list-checks" size={11} color={token("primary")} />
                  <Text class="text-[11px] font-medium text-foreground">{t("tools.task.open_board")}</Text>
                </Button>
              </If>
            </View>
            <If when={Boolean(parsed().task?.resultSummary)}>
              <View class="rounded-lg border border-border/80 bg-background/70 px-2.5 py-1.5">
                <Text style={{ userSelect: "text" }} class="text-xs leading-5 text-foreground">
                  {parsed().task!.resultSummary}
                </Text>
              </View>
            </If>
            <If when={(parsed().task?.waitingOn.length ?? 0) > 0}>
              <Text class="text-[11px] text-warning">
                {t("task.waiting_on", { deps: parsed().task!.waitingOn.join(", ") })}
              </Text>
            </If>
            <If when={unlockedSummary().length > 0}>
              <View class="rounded-lg border border-success/30 bg-success/10 px-2.5 py-1.5">
                <Text style={{ userSelect: "text" }} class="text-xs font-medium text-success">
                  {t("tools.task.unlocked", { tasks: unlockedSummary() })}
                </Text>
              </View>
            </If>
            <If when={parsed().action === "list" && parsed().tasks.length > 0}>
              <View class="gap-1">
                <Each of={parsed().tasks.slice(0, 8)} key={(entry, idx) => entry.taskId || String(idx)}>
                  {(entry) => (
                    <View class="flex-row items-center gap-1.5 rounded-lg border border-border/70 bg-background/60 px-2 py-1">
                      <If when={entry().number > 0}>
                        <Text class="font-mono text-[11px] font-semibold text-primary">
                          {`#${entry().number}`}
                        </Text>
                      </If>
                      <Text class={`rounded-full border px-1.5 py-0.5 text-[10px] font-medium ${teamTaskStatusBadgeClass(entry().status)}`}>
                        {teamTaskStatusText(entry().status)}
                      </Text>
                      <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-foreground">
                        {entry().title}
                      </Text>
                      <If when={Boolean(entry().assignee)}>
                        <Text class="shrink-0 text-[10px] text-muted-foreground">
                          {`@${entry().assignee}`}
                        </Text>
                      </If>
                    </View>
                  )}
                </Each>
              </View>
            </If>
          </>
        )}
      </If>
      <If when={info() === null}>
        <Text
          style={{ userSelect: "text" }}
          class={props.error ? "font-mono text-xs text-destructive" : "font-mono text-xs text-muted-foreground"}
        >
          {props.output() || props.detail() || t("tools.no_output")}
        </Text>
      </If>
    </View>
  );
}

function ToolBody(props: UiContext & { item: Accessor<ToolItem> }) {
  const item = () => props.item();
  if ((item().status === "input" || item().status === "running") && (item().tool === "Write" || item().tool === "Edit")) {
    return <StreamingDiffBody {...props} />;
  }
  return (
    <View>
      <If when={item().edit}>
        {(edit) => (
          <View class={props.themeStore.classes("diff.root", "h-80 overflow-hidden rounded-xl border border-border bg-tool-surface")}>
            <DiffView
              class="h-full w-full"
              patch={edit().unified_diff}
              language={edit().path}
              layout="unified"
              softWrap
              classes={{
                gutter: props.themeStore.classes("diff.gutter", "bg-tool-surface"),
                lineAdded: props.themeStore.classes("diff.line-added", "bg-diff-added"),
                lineDeleted: props.themeStore.classes("diff.line-deleted", "bg-diff-deleted"),
                wordAdded: props.themeStore.classes("diff.word-added", "bg-diff-added-word"),
                wordDeleted: props.themeStore.classes("diff.word-deleted", "bg-diff-deleted-word"),
                indicatorAdded: "bg-success",
                indicatorDeleted: "bg-destructive",
                separator: "bg-muted text-muted-foreground",
                fileHeader: "bg-secondary text-secondary-foreground",
              }}
            />
          </View>
        )}
      </If>
      <If when={!item().edit && item().tool === "Read" && (item().status === "done" || item().status === "error")}>
        <ReadBody {...props} />
      </If>
      <If when={!item().edit && isExecTool(item().tool) && item().status !== "input"}>
        <BashBody {...props} />
      </If>
      <If when={!item().edit && (item().tool === "Glob" || item().tool === "Grep") && item().status === "done"}>
        <SearchBody {...props} />
      </If>
      <If when={!item().edit && (item().tool === "MemoryUpdate" || item().tool === "MemorySearch") && item().status !== "input"}>
        <MemoryToolBody
          {...props}
          id={item().id}
          tool={item().tool}
          detail={() => item().detail}
          output={() => item().output}
          error={item().status === "error"}
        />
      </If>
      <If when={!item().edit && isTaskTool(item().tool) && item().status !== "input"}>
        <TeamTaskToolBody
          {...props}
          id={item().id}
          tool={item().tool}
          detail={() => item().detail}
          output={() => item().output}
          error={item().status === "error"}
        />
      </If>
      <If when={
        !item().edit &&
        !(item().tool === "Read" && (item().status === "done" || item().status === "error")) &&
        !(isExecTool(item().tool) && item().status !== "input") &&
        !((item().tool === "Glob" || item().tool === "Grep") && item().status === "done") &&
        !((item().tool === "MemoryUpdate" || item().tool === "MemorySearch") && item().status !== "input") &&
        !(isTaskTool(item().tool) && item().status !== "input")
      }>
        <GenericBody {...props} />
      </If>
    </View>
  );
}

function AgentCards(props: ToolContext & { item: Accessor<ToolItem> }) {
  const agents = () => props.item().agents ?? [];
  const status = () => props.item().status;
  const complete = () => agents().filter((agent) =>
    agent.finished || (!agent.background && status() !== "input" && status() !== "running")
  ).length;
  const ordered = () => agents().map((agent, index) => ({ agent, index })).sort((a, b) => {
    if (props.item().tool !== "AgentSwarm") return a.index - b.index;
    const aDone = a.agent.finishedSeq !== undefined;
    const bDone = b.agent.finishedSeq !== undefined;
    return Number(bDone) - Number(aDone) || (a.agent.finishedSeq ?? a.index) - (b.agent.finishedSeq ?? b.index);
  });
  const parent = () => {
    const first = agents()[0];
    if (!first) return null;
    return (
      <Button
        testID={`swarm-parent-${props.item().id}`}
        class="w-full flex-row items-center gap-3 rounded-lg border border-border bg-tool-surface p-3 hover:bg-accent"
        onPress={() => toggleExpanded(props, `swarm-${props.item().id}`)}
      >
        <View class="h-10 w-10 shrink-0 items-center justify-center rounded-md bg-accent">
          <Icon name="bot" size={20} color={token("foreground")} />
        </View>
        <View class="min-w-0 flex-1 gap-0.5">
          <Text style={{ numberOfLines: 1 }} class="text-left text-sm font-medium text-foreground">
            {first.description || props.item().summary}
          </Text>
          <Text style={{ numberOfLines: 1 }} class="text-left text-xs text-muted-foreground">
            {first.model || first.profile}
          </Text>
        </View>
        <Text class="shrink-0 text-sm text-info">{t("tools.agents_complete", { done: complete(), total: agents().length })}</Text>
      </Button>
    );
  };
  const rows = () => (
    <View class="gap-1">
      <Each of={ordered()} key={(entry) => entry.agent.agent_id}>
        {(entry) => (
          <AgentRow
            {...props}
            agent={() => entry().agent}
            status={status()}
            approvalPending={props.item().approvalPending ?? false}
          />
        )}
      </Each>
    </View>
  );
  if (props.item().tool === "AgentSwarm") {
    const open = () => !props.activityPreview && props.store.isExpanded(`swarm-${props.item().id}`);
    return (
      <Disclosure
        open={open}
        onToggle={() => toggleExpanded(props, `swarm-${props.item().id}`)}
        testID={`swarm-${props.item().id}`}
        rail
        content={
          <View class="gap-1">
            {parent()}
            <List
              viewport="parent"
              class="w-full"
              contentClass="gap-1"
              each={ordered()}
              keyExtractor={(entry) => entry.agent.agent_id}
              estimatedItemSize={80}
            >
              {(entry, index) => (
                <AgentRow
                  {...props}
                  agent={() => entry().agent}
                  status={status()}
                  approvalPending={props.item().approvalPending ?? false}
                  index={index() + 1}
                />
              )}
            </List>
          </View>
        }
      >
        <DisclosureTrigger class="group w-full min-w-0 flex-row items-center gap-2 py-1">
          {(hovered) => (
            <>
              <Icon name="bot" size={16} color={token(hovered() ? "foreground" : "muted-foreground")} />
              <Text class={hovered() ? "shrink-0 text-sm font-medium leading-5 text-foreground" : "shrink-0 text-sm font-medium leading-5 text-muted-foreground"}>Swarm</Text>
              <Text style={{ numberOfLines: 1 }} class={hovered() ? "min-w-0 shrink text-sm leading-5 text-foreground" : "min-w-0 shrink text-sm leading-5 text-muted-foreground"}>{props.item().summary}</Text>
              <Text class="shrink-0 text-xs text-info">{t("tools.agents_complete", { done: complete(), total: agents().length })}</Text>
              <Icon name={open() ? "chevron-down" : "chevron-right"} size={14} color={token(hovered() ? "foreground" : "muted-foreground")} />
            </>
          )}
        </DisclosureTrigger>
      </Disclosure>
    );
  }
  return rows();
}

function AgentRow(props: UiContext & {
  agent: Accessor<AgentCard>;
  status: ToolItem["status"];
  approvalPending: boolean;
  index?: number;
}) {
  const agent = () => props.agent();
  const failed = () => props.status === "error";
  const done = () => agent().finished || (!agent().background && props.status !== "input" && props.status !== "running");
  const waiting = () => !agent().background && props.approvalPending;
  const running = () => agent().background
    ? !agent().finished
    : (props.status === "input" || props.status === "running") && !agent().finished && !props.approvalPending;
  return (
    <View class="overflow-hidden rounded-xl border border-border bg-tool-surface">
      <Button
        testID={`agent-${agent().agent_id}`}
        class="flex-row items-center gap-3 px-3 py-3 hover:bg-accent"
        onPress={() => props.store.openSubagent(agent().agent_id)}
      >
        <View class="h-9 w-9 shrink-0 items-center justify-center rounded-lg bg-info/10">
          <Icon name="bot" size={18} color={token("info")} />
        </View>
        <View class="min-w-0 flex-1 gap-0.5">
          <Text style={{ numberOfLines: 1 }} class="text-left text-sm font-medium text-foreground">{agent().description}</Text>
          <Text style={{ numberOfLines: 1 }} class={failed() ? "text-left text-xs text-destructive" : "text-left text-xs text-muted-foreground"}>
            {failed() ? t("tools.failed") : `${agent().profile} · ${agent().model}`}
          </Text>
          <If when={running() && agent().live_note}>
            <View class="flex-row items-center gap-1.5">
              <ActivityOrb variant="weaving" size={13} themeStore={props.themeStore} />
              <Text style={{ numberOfLines: 1 }} class="min-w-0 text-xs text-muted-foreground">{agent().live_note}</Text>
            </View>
          </If>
        </View>
        <If when={waiting()}>
          <Text testID={`agent-waiting-${agent().agent_id}`} class="shrink-0 text-xs text-warning">{t("tools.waiting_approval")}</Text>
        </If>
        <If when={!waiting() && running()}>
          <ActivityOrb variant="weaving" size={16} themeStore={props.themeStore} />
        </If>
        <If when={!waiting() && !running() && failed()}>
          <Text testID={`agent-failed-${agent().agent_id}`} class="shrink-0 text-xs text-destructive">{t("tools.failed")}</Text>
        </If>
        <If when={!waiting() && !running() && !failed() && done()}>
          <Icon testID={`agent-complete-${agent().agent_id}`} name="circle-check" size={16} color={token("success")} />
        </If>
        <If when={props.index !== undefined}>
          <Text class="w-6 shrink-0 text-right text-xs text-muted-foreground">{String(props.index).padStart(2, "0")}</Text>
        </If>
      </Button>
    </View>
  );
}

function PlanCard(props: ToolContext & { item: Accessor<ToolItem> }) {
  const item = () => props.item();
  const open = () => !props.activityPreview && props.store.isExpanded(`plan-${item().id}`);
  const approved = () => item().output.includes("Plan approved");
  const statusLabel = () => item().status !== "done"
    ? t("tools.plan_pending")
    : approved() ? t("tools.plan_approved") : t("tools.plan_rejected");
  const statusColor = () => token(item().status !== "done" ? "warning" : approved() ? "success" : "destructive");
  const plan = () => {
    try {
      const detail = JSON.parse(item().detail) as { plan?: string };
      return detail.plan || item().output || item().detail;
    } catch {
      return item().output || item().detail;
    }
  };
  return (
    <View class="overflow-hidden rounded-xl border border-border bg-tool-surface">
      <Disclosure
        open={open}
        onToggle={() => toggleExpanded(props, `plan-${item().id}`)}
        testID={`plan-${item().id}`}
        contentClass="border-t border-border p-3"
        content={<TextView markdown={plan()} selectable classes={{ root: "text-sm leading-6 text-foreground" }} />}
      >
        <DisclosureTrigger class="group flex-row items-center gap-2 px-3 py-2">
          {(hovered) => (
            <>
              <Icon name="lightbulb" size={16} color={token("info")} />
              <Text class={hovered() ? "shrink-0 text-sm leading-5 text-foreground" : "shrink-0 text-sm leading-5 text-muted-foreground"}>{t("tools.exit_plan")}</Text>
              <Text class="min-w-0 text-sm leading-5" style={{ color: statusColor() }}>{statusLabel()}</Text>
              <Icon name={open() ? "chevron-down" : "chevron-right"} size={14} color={token(hovered() ? "foreground" : "muted-foreground")} />
            </>
          )}
        </DisclosureTrigger>
      </Disclosure>
    </View>
  );
}

function ToolImagePreviews(props: ToolContext & { item: Accessor<ToolItem> }) {
  const item = () => props.item();
  const imageNums = () => item().imageNums ?? [];
  return (
    <If when={!props.activityPreview && imageNums().length > 0}>
      <View class="flex-row flex-wrap gap-2 pl-6 pt-1.5">
        <Each of={imageNums()} key={(number) => number}>
          {(number, index) => {
            const label = () => t("tools.screenshot_label", { index: index() + 1 });
            return (
              <SessionImageTile
                store={props.store}
                sessionId={() => props.store.current()}
                imageNumber={number}
                testID={`tool-image-${item().id}-${number()}`}
                accessibilityLabel={label()}
                class="h-24 w-40 rounded-lg border border-border bg-tool-surface hover:border-foreground/40"
                imageClass="h-24 w-40"
                iconSize={20}
                onPress={(src) => props.onImage?.(src, label())}
              />
            );
          }}
        </Each>
      </View>
    </If>
  );
}

function parseDispatchedSessionOutput(
  tool: string,
  output: string,
): { sessionId: string; branch: string | null } | null {
  if (tool !== "ControlPlaneSessionCreate" && tool !== "ControlPlaneSessionSend") return null;
  if (!output.trim().startsWith("{")) return null;
  try {
    const parsed = JSON.parse(output) as Record<string, unknown>;
    const sessionId = typeof parsed.session_id === "string" ? parsed.session_id.trim() : "";
    if (!sessionId) return null;
    const branch = typeof parsed.worktree_branch === "string" && parsed.worktree_branch.trim()
      ? parsed.worktree_branch.trim()
      : null;
    return { sessionId, branch };
  } catch {
    return null;
  }
}

function ControlPlaneSessionJump(props: ToolContext & { item: Accessor<ToolItem> }) {
  const info = () =>
    props.item().status === "done"
      ? parseDispatchedSessionOutput(props.item().tool, props.item().output)
      : null;
  return (
    <If when={info() !== null}>
      <View class="flex-row flex-wrap items-center gap-2 pl-6 pt-0.5">
        <If when={Boolean(info()!.branch)}>
          <View class="flex-row items-center gap-1 rounded-full bg-muted px-2 py-0.5">
            <Icon name="git-branch" size={11} color={token("primary")} />
            <Text class="font-mono text-[11px] text-foreground">{info()!.branch}</Text>
          </View>
        </If>
        <Button
          testID={`tool-open-session-${info()!.sessionId}`}
          class="flex-row items-center gap-1 rounded-full border border-border bg-accent/60 px-2.5 py-0.5 hover:bg-accent"
          onPress={() => props.store.openDispatchedSession(info()!.sessionId, false)}
        >
          <Icon name="arrow-up-right" size={11} color={token("foreground")} />
          <Text class="text-xs font-medium text-foreground">{t("messages.notification.open_session")}</Text>
        </Button>
      </View>
    </If>
  );
}

export function ToolRow(props: ToolContext & { item: Accessor<ToolItem> }) {
  const item = () => props.item();
  const open = () => !props.activityPreview && props.store.isExpanded(item().id);
  const running = () => (item().status === "input" || item().status === "running") && !item().approvalPending;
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
    if (current.tool !== "Write" && current.tool !== "Edit") return "";
    if (current.summary || current.edit) return "";
    return partialJsonField(current.detail, "path");
  });
  const taskWaitIds = (): string[] | null => {
    const parse = (source: string): string[] | null => {
      try {
        const args = JSON.parse(source) as { task_ids?: unknown };
        if (!Array.isArray(args.task_ids)) return [];
        return args.task_ids
          .filter((id): id is string => typeof id === "string")
          .map((id) => id.trim())
          .filter(Boolean);
      } catch {
        return null;
      }
    };
    const fromDetail = parse(item().detail);
    if (fromDetail?.length) return fromDetail;
    return parse(item().summary) ?? fromDetail;
  };
  const summary = () => {
    if (item().tool === "MemoryUpdate") {
      const parsed = parseMemoryUpdate(item().detail, item().output);
      if (parsed) {
        const parts = [parsed.file, memoryActionLabel(parsed.action)].filter(Boolean);
        return parts.join(" · ");
      }
    }
    if (item().tool === "MemorySearch") {
      const parsed = parseMemorySearch(item().detail, item().output);
      if (parsed) {
        return parsed.query || parsed.file || memoryScopeLabel(parsed.scope);
      }
    }
    if (isTaskTool(item().tool)) {
      const parsed = parseTaskTool(item().tool, item().detail, item().output);
      if (parsed?.task) {
        const ref = parsed.task.number > 0 ? `#${parsed.task.number}` : "";
        const status = parsed.task.status ? teamTaskStatusText(parsed.task.status) : "";
        return [ref, parsed.task.title, status].filter(Boolean).join(" · ");
      }
      if (parsed?.action === "list") {
        return t("tools.task.count", { count: parsed.tasks.length });
      }
    }
    if (item().tool === "JobWait") {
      if (item().status === "input") return "…";
      const ids = taskWaitIds();
      if (ids === null) return item().summary.split(/\s+/).join(" ");
      return ids.length > 0 ? ids.join(", ") : t("tools.wait_any");
    }
    if (item().summary) return item().summary.split(/\s+/).join(" ");
    if (item().tool === "Write" || item().tool === "Edit") {
      const path = streamingPath();
      if (path) return path;
      if (item().status === "input") return "";
    }
    if (item().status === "input") {
      return streamingToolInputPreview(item().tool, item().detail);
    }
    const preview = item().detail.length > 256 ? item().detail.slice(0, 256) : item().detail;
    return preview.split(/\s+/).join(" ") || "…";
  };
  const fileChip = () => {
    if (item().edit) return pathParts(summary());
    if (running() && (item().tool === "Write" || item().tool === "Edit")) {
      const path = streamingPath();
      return path ? pathParts(path) : null;
    }
    return null;
  };
  const failureReason = () => {
    const collapsed = item().output.split(/\s+/).join(" ");
    return collapsed.length > 200 ? `${collapsed.slice(0, 199).trimEnd()}…` : collapsed;
  };
  if (item().tool === "ExitPlanMode") return <PlanCard {...props} />;
  const customRenderer = computed(
    () => {
      if (!props.uiExtensions) return null;
      const current = item();
      const target = effectiveToolName(current);
      return props.uiExtensions.findToolRenderer(target)
        ?? (target !== current.tool ? props.uiExtensions.findToolRenderer(current.tool) : null);
    },
    {
      equals: (a, b) =>
        a === b || (a !== null && b !== null && a.extensionId === b.extensionId && a.id === b.id),
    },
  );
  const renderCustomTool = (renderer: NonNullable<ReturnType<typeof customRenderer>>) => {
    if (!props.uiExtensions) return null;
    const rendered = renderer.render({
      api: props.uiExtensions.apiFor(renderer.extensionId),
      extensionId: renderer.extensionId,
      item: () => {
        const current = item();
        return {
          id: current.id,
          tool: current.tool,
          summary: current.summary,
          detail: current.detail,
          output: current.output,
          status: current.status,
          approvalPending: Boolean(current.approvalPending),
          liveNote: current.liveNote,
        };
      },
    });
    return rendered ? { renderer, element: rendered } : null;
  };
  const renderDefaultCard = () => (
    <View class="w-full">
      <If when={(item().agents?.length ?? 0) > 0}>
        <AgentCards {...props} />
      </If>
      <If when={(item().agents?.length ?? 0) === 0}>
        <Disclosure
          open={open}
          customTrigger
          contentClass="pt-2"
          content={<ToolBody {...props} />}
        >
          <View class="w-full">
            <DisclosureTrigger
              role="button"
              testID={`tool-${item().id}`}
              accessibilityState={{ expanded: open() }}
              class="group w-full min-w-0 flex-row items-center gap-2 py-1"
              onPress={() => toggleExpanded(props, item().id)}
            >
              {(hovered) => (
                <>
                  <If when={running()}>
                    <ActivityOrb
                      variant={orbVariantForTool(effectiveToolName(item()))}
                      size={18}
                      themeStore={props.themeStore}
                    />
                  </If>
                  <If when={!running()}>
                    <Icon name={toolIcon(item().tool)} size={16} color={token(hovered() ? "foreground" : "muted-foreground")} />
                  </If>
                  <If when={running()}>
                    <ShimmerText active baseOpacity={0.6} class="shrink-0" textClass="text-sm leading-5">
                      {toolLabel(item().tool, true)}
                    </ShimmerText>
                  </If>
                  <If when={!running()}>
                    <Text class={hovered() ? "shrink-0 text-sm font-medium leading-5 text-foreground" : "shrink-0 text-sm font-medium leading-5 text-muted-foreground"}>
                      {toolLabel(item().tool, false)}
                    </Text>
                  </If>
                  <If when={item().tool === "Read"}>
                    <ContextMenu
                      class="min-w-0 shrink"
                      {...popupGlassProps("menu")}
                      popupClass={`w-48 rounded-xl border border-border bg-popover/85 p-1 shadow-xl ${POPUP_MOTION_CLASS}`}
                      trigger={
                        <Button
                          testID="read-path"
                          class="w-full min-w-0"
                          onPress={() => props.store.openFile(item().summary, readFirstLine(item().output))}
                        >
                          <Text style={{ numberOfLines: 1 }} class={hovered() ? "text-left text-sm text-foreground hover:underline" : "text-left text-sm text-muted-foreground hover:text-foreground hover:underline"}>
                            {summary()}
                          </Text>
                        </Button>
                      }
                    >
                      <MenuItem testID="read-copy-path" class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1.5 hover:bg-accent" onSelect={() => void Clipboard.writeText(item().summary)}>
                        <Icon name="copy" size={13} color={token("muted-foreground")} />
                        <Text class="flex-1 text-sm text-foreground">{t("sidebar.copy_path")}</Text>
                      </MenuItem>
                      <MenuItem testID="read-open-right" class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1.5 hover:bg-accent" onSelect={() => props.store.openFile(item().summary, readFirstLine(item().output))}>
                        <Icon name="eye" size={13} color={token("muted-foreground")} />
                        <Text class="flex-1 text-sm text-foreground">{t("tools.open_file_right")}</Text>
                      </MenuItem>
                      <If when={!props.store.remoteDeviceId()}>
                        <MenuItem testID="read-reveal-path" class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1.5 hover:bg-accent" onSelect={() => void revealLocalPath(item().summary, props.store.cwd())}>
                          <Icon name="folder-open" size={13} color={token("muted-foreground")} />
                          <Text class="flex-1 text-sm text-foreground">{t("tools.reveal_in_file_manager")}</Text>
                        </MenuItem>
                        <MenuItem testID="read-open-external" class="flex-row items-center gap-2 rounded-(--radius) px-2 py-1.5 hover:bg-accent" onSelect={() => void openLocalPath(item().summary, props.store.cwd())}>
                          <Icon name="external-link" size={13} color={token("muted-foreground")} />
                          <Text class="flex-1 text-sm text-foreground">{t("tools.open_in_default_app")}</Text>
                        </MenuItem>
                      </If>
                    </ContextMenu>
                    <If when={readLineCount(item().output) > 0}>
                      <Text class="shrink-0 text-xs text-muted-foreground">{t("tools.lines", { count: readLineCount(item().output) })}</Text>
                    </If>
                  </If>
                  <If when={item().tool !== "Read"}>
                    <If when={fileChip()}>
                      {(chip) => (
                        <View class="min-w-0 shrink flex-row items-center gap-1">
                          <Text class="shrink-0 text-sm text-foreground">{chip().name}</Text>
                          <If when={chip().directory}>
                            <Text style={{ numberOfLines: 1 }} class={hovered() ? "min-w-0 shrink text-sm text-foreground" : "min-w-0 shrink text-sm text-muted-foreground"}>{chip().directory}</Text>
                          </If>
                        </View>
                      )}
                    </If>
                    <If when={!fileChip() && Boolean(summary())}>
                      <Text style={{ numberOfLines: 1 }} class={hovered() ? "min-w-0 shrink text-sm leading-5 text-foreground" : "min-w-0 shrink text-sm leading-5 text-muted-foreground"}>{summary()}</Text>
                    </If>
                  </If>
                  <If when={item().edit}>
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
                  <If when={item().approvalPending}>
                    <Text class="shrink-0 text-xs text-warning">{t("tools.waiting_approval")}</Text>
                  </If>
                  <If when={item().status === "error"}>
                    <View
                      testID={`tool-error-${item().id}`}
                      class="h-5 w-5 shrink-0 items-center justify-center"
                      hitSlop={4}
                      tooltip={
                        <Tooltip delay={300} class="max-w-80 rounded-md border border-border bg-popover px-2 py-1 shadow-lg">
                          <Text class="text-xs text-foreground">{failureReason()}</Text>
                        </Tooltip>
                      }
                    >
                      <Icon name="x" size={13} color={token("destructive")} />
                    </View>
                  </If>
                  <Icon name={open() ? "chevron-down" : "chevron-right"} size={14} color={token(hovered() ? "foreground" : "muted-foreground")} />
                </>
              )}
            </DisclosureTrigger>
            <If when={item().liveNote && running()}>
              <View class="flex-row items-center gap-2 pl-6">
                <ActivityOrb variant="working" size={13} themeStore={props.themeStore} />
                <Text style={{ numberOfLines: 1 }} class="min-w-0 flex-1 text-xs text-muted-foreground">{item().liveNote}</Text>
              </View>
            </If>
            <ControlPlaneSessionJump {...props} item={item} />
            <ToolImagePreviews {...props} />
          </View>
        </Disclosure>
      </If>
    </View>
  );
  return (
    <>
      <If when={customRenderer()}>
        {(renderer) => (
          <ExtensionBoundary
            extensionId={renderer().extensionId}
            slot={`tool:${renderer().id}`}
            fallback={renderDefaultCard}
            render={() => renderCustomTool(renderer())?.element ?? renderDefaultCard()}
          />
        )}
      </If>
      <If when={!customRenderer()}>{renderDefaultCard()}</If>
    </>
  );
}
