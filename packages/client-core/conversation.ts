import { t, tCount, type MessageKey } from "./i18n";
import type { ChatItem, EditDiff, MarkdownItem, JobStatus, ToolItem, TurnState, TurnUsageStats } from "./protocol";
import type { IconName } from "./icon-types";

export type TurnFoldMode = "compact" | "timeline";

export interface ConversationRowOptions {
  /**
   * Controls how a completed turn folds intermediate work:
   * - `"compact"` (default): folds reasoning, tools, and intermediate markdown
   *   before the final answer into a single "Worked for N s" row.
   * - `"timeline"`: keeps every markdown reply visible outside and only groups
   *   adjacent reasoning/tool calls into single-layer activity rows.
   */
  turnFoldMode?: TurnFoldMode;
  /**
   * Tools returning true (e.g. plugin tools backed by a custom UI renderer)
   * stay visible outside the collapsed "Worked for N s" fold and activity
   * clusters, matching `ExitPlanMode`.
   */
  isProminentTool?: (item: ToolItem) => boolean;
}

/**
 * Unwraps deferred `CallTool` proxy calls into the underlying MCP or plugin
 * tool name (e.g. `"RenderUi"`), falling back to `item.tool` when unknown.
 */
export function effectiveToolName(item: Pick<ToolItem, "tool" | "summary" | "detail">): string {
  if (item.tool !== "CallTool") return item.tool;
  const trimmedDetail = item.detail.trim();
  if (trimmedDetail.startsWith("{") && trimmedDetail.endsWith("}")) {
    try {
      const parsed = JSON.parse(trimmedDetail) as Record<string, unknown>;
      if (typeof parsed.name === "string" && parsed.name.trim()) {
        return parsed.name.trim();
      }
    } catch {
      // Fall through to summary / partial extraction while streaming.
    }
  }
  const summary = item.summary.trim().replace(/^CallTool\s+/, "");
  if (summary) {
    const head = summary.split(/\s*·\s*|\s+/, 1)[0]?.trim();
    if (head && !head.startsWith("{") && !head.startsWith("[")) return head;
  }
  const fromDetail = partialJsonField(item.detail, "name").trim();
  if (fromDetail) return fromDetail;
  return item.tool;
}

/**
 * Returns true when a tool produced user-facing visual media (e.g. desktop or
 * browser screenshots, image reads, or plugin-generated images) that should
 * stay immediately visible instead of being buried in a collapsed work fold.
 */
export function hasVisualToolOutput(item: Pick<ToolItem, "imageNums">): boolean {
  return (item.imageNums?.length ?? 0) > 0;
}

function isProminentToolItem(item: ChatItem, options?: ConversationRowOptions): boolean {
  if (item.kind !== "tool") return false;
  return (
    item.tool === "ExitPlanMode"
    || Boolean(item.approvalPending)
    || hasVisualToolOutput(item)
    || Boolean(options?.isProminentTool?.(item))
  );
}

/**
 * Selects which tool calls in a completed turn stay directly visible outside
 * the collapsed "Worked for N s" fold:
 * - `ExitPlanMode` and approval-pending tools always stay visible.
 * - Among custom UI plugin tools (e.g. `RenderUi`), only the last call per
 *   effective tool name stays visible; earlier superseded calls fold into work.
 * - Among visual-output tools (screenshots / images), only the last one stays
 *   visible so multi-step automation turns do not flood the transcript.
 */
function prominentToolIdsForTurn(
  group: ChatItem[],
  options?: ConversationRowOptions,
): Set<string> {
  const prominent = new Set<string>();
  let lastVisualId: string | null = null;
  const lastCustomByTool = new Map<string, string>();
  for (const entry of group) {
    if (entry.kind !== "tool") continue;
    if (entry.tool === "ExitPlanMode" || entry.approvalPending) {
      prominent.add(entry.id);
    }
    if (options?.isProminentTool?.(entry)) {
      lastCustomByTool.set(effectiveToolName(entry), entry.id);
    } else if (hasVisualToolOutput(entry)) {
      lastVisualId = entry.id;
    }
  }
  if (lastVisualId) prominent.add(lastVisualId);
  for (const id of lastCustomByTool.values()) prominent.add(id);
  return prominent;
}

export type ConversationRow =
  | { id: string; type: "item"; item: ChatItem }
  | { id: string; type: "activity"; items: ChatItem[] }
  | { id: string; type: "work"; turn: TurnState; items: ChatItem[] }
  | { id: string; type: "changes"; turn: TurnState }
  | { id: string; type: "actions"; turn: TurnState; markdown: MarkdownItem[] };

export type ConversationActivityRow = Extract<ConversationRow, { type: "item" | "activity" }>;

export function groupConversationActivity(
  items: ChatItem[],
  options?: ConversationRowOptions,
  prominentIds?: Set<string>,
): ConversationActivityRow[] {
  const rows: ConversationActivityRow[] = [];
  let activity: ChatItem[] = [];
  const flush = () => {
    if (activity.length === 1) rows.push({ id: `item-${activity[0].id}`, type: "item", item: activity[0] });
    if (activity.length > 1) rows.push({ id: `activity-${activity[0].id}`, type: "activity", items: [...activity] });
    activity = [];
  };
  for (const item of items) {
    const isProminent = prominentIds
      ? (item.kind === "tool" && prominentIds.has(item.id))
      : isProminentToolItem(item, options);
    if ((item.kind === "reasoning" || item.kind === "tool") && !isProminent) {
      activity.push(item);
      continue;
    }
    flush();
    rows.push({ id: `item-${item.id}`, type: "item", item });
  }
  flush();
  return rows;
}

type ActivityCategory = "grep" | "glob" | "command" | "web_search" | "reasoning" | "tools";
const activityCategoryOrder: ActivityCategory[] = ["grep", "glob", "command", "web_search", "reasoning", "tools"];

function activityCategory(item: ChatItem): ActivityCategory | null {
  if (item.kind === "reasoning") return "reasoning";
  if (item.kind !== "tool") return null;
  if (item.tool === "Grep") return "grep";
  if (item.tool === "Glob") return "glob";
  if (isExecTool(item.tool) || item.tool === "WriteStdin") return "command";
  if (item.tool === "WebSearch") return "web_search";
  return "tools";
}

export function activitySummary(items: ChatItem[]): string {
  const counts = new Map<ActivityCategory, { count: number; failures: number }>();
  for (const item of items) {
    // A pending input card has not run yet: it streams in before execution and
    // is claimed by the same row once the call starts.
    if (item.kind === "tool" && item.status === "input") continue;
    // A thought in progress is not a completed "thought N times" entry.
    if (item.kind === "reasoning" && item.streaming) continue;
    const category = activityCategory(item);
    if (!category) continue;
    const current = counts.get(category) ?? { count: 0, failures: 0 };
    current.count += 1;
    if (item.kind === "tool" && item.status === "error") current.failures += 1;
    counts.set(category, current);
  }
  return activityCategoryOrder.flatMap((category) => {
    const current = counts.get(category);
    if (!current) return [];
    const summary = tCount(`messages.activity.${category}`, current.count);
    const failures = current.failures ? tCount("messages.activity.failures", current.failures) : "";
    return [`${summary}${failures}`];
  }).join(" · ");
}

/**
 * Pick the active preview item for a collapsed activity group.
 * Actively executing tools (`running`) and streaming reasoning take precedence
 * over queued `input` calls so serial execution tracks the tool actually
 * running rather than staying pinned on the last queued call.
 */
export function activeActivityPreviewItem(items: readonly ChatItem[]): ChatItem | undefined {
  const running = items.findLast(
    (item) =>
      (item.kind === "reasoning" && item.streaming)
      || (item.kind === "tool" && item.status === "running" && !item.approvalPending),
  );
  if (running) return running;
  return items.findLast(
    (item) => item.kind === "tool" && item.status === "input" && !item.approvalPending,
  );
}

/** Count all tool calls (queued, running, or settled) inside an activity group. */
export function activityToolCount(items: readonly ChatItem[]): number {
  let count = 0;
  for (const item of items) {
    if (item.kind === "tool") count += 1;
  }
  return count;
}

function turnIdOf(item: ChatItem): string | undefined {
  return item.kind === "markdown" || item.kind === "reasoning" || item.kind === "tool"
    ? item.turnId
    : undefined;
}

/// A background notification that arrives between a turn's items belongs to
/// that turn (and its work fold) instead of splitting the turn in two. Only a
/// notification whose next turn item is the same turn counts; one between two
/// turns stays standalone.
function continuesTurn(items: ChatItem[], index: number, turnId: string): boolean {
  let look = index;
  while (look < items.length && items[look].kind === "notification") look += 1;
  return look < items.length && turnIdOf(items[look]) === turnId;
}

/// The final markdown answer stays outside the work fold; trailing background
/// notifications do not turn it into work.
function bodyEndOf(group: ChatItem[]): number {
  let end = group.length;
  while (end > 0 && group[end - 1].kind === "notification") end -= 1;
  return end > 0 && group[end - 1].kind === "markdown" ? end - 1 : group.length;
}

export function buildConversationRows(
  items: ChatItem[],
  turns: TurnState[],
  options?: ConversationRowOptions,
): ConversationRow[] {
  const rows: ConversationRow[] = [];
  let index = 0;
  while (index < items.length) {
    const item = items[index];
    const turnId = turnIdOf(item);
    if (!turnId) {
      rows.push({ id: `item-${item.id}`, type: "item", item });
      index += 1;
      continue;
    }
    const group: ChatItem[] = [];
    while (index < items.length) {
      const next = items[index];
      const nextTurn = turnIdOf(next);
      if (nextTurn !== turnId) {
        if (next.kind === "notification" && group.length > 0 && continuesTurn(items, index, turnId)) {
          group.push(next);
          index += 1;
          continue;
        }
        break;
      }
      group.push(next);
      index += 1;
    }
    const turn = turns.find((candidate) => candidate.id === turnId);
    const ended = turn?.status === "done" || turn?.status === "stopped";
    const hasWork = group.some((entry) => entry.kind === "reasoning" || entry.kind === "tool");
    const collapseWork = (options?.turnFoldMode ?? "compact") === "compact";
    // Only a trailing markdown is the final answer left outside the work row.
    // A turn that ends on a tool or reasoning item (for example a subagent
    // stopped on a tool call) folds all of its work, so the work row never
    // opens empty while the work sits below it.
    const bodyEnd = bodyEndOf(group);
    const prominentIds = turn && ended && hasWork ? prominentToolIdsForTurn(group, options) : null;
    const workItems = turn && ended && hasWork && collapseWork
      ? group.filter((entry, entryIndex) => {
        const foldable = entry.kind === "reasoning" || entry.kind === "tool" || entry.kind === "markdown" || entry.kind === "notification";
        return entryIndex < bodyEnd && foldable && !prominentIds!.has(entry.id);
      })
      : [];
    const workItemSet = new Set(workItems);
    if (turn && ended && hasWork && collapseWork && workItems.length > 0) {
      rows.push({ id: `work-${turnId}`, type: "work", turn, items: workItems });
    }
    rows.push(
      ...groupConversationActivity(
        group.filter((entry) => !workItemSet.has(entry)),
        options,
        prominentIds ?? undefined,
      ),
    );
    if (turn?.changes.length) rows.push({ id: `changes-${turnId}`, type: "changes", turn });
    if (turn && ended) {
      rows.push({
        id: `actions-${turnId}`,
        type: "actions",
        turn,
        markdown: group.filter((entry): entry is MarkdownItem => entry.kind === "markdown"),
      });
    }
  }
  return rows;
}

export function flattenConversationRows(
  items: ChatItem[],
  turns: TurnState[],
  isTurnExpanded: (id: string) => boolean,
  options?: ConversationRowOptions,
): ConversationRow[] {
  const rows: ConversationRow[] = [];
  const pushGrouped = (entries: ChatItem[], prominentIds?: Set<string>) => {
    for (const child of groupConversationActivity(entries, options, prominentIds)) rows.push(child);
  };
  let index = 0;
  while (index < items.length) {
    const item = items[index];
    const turnId = turnIdOf(item);
    if (!turnId) {
      rows.push({ id: `item-${item.id}`, type: "item", item });
      index += 1;
      continue;
    }
    const group: ChatItem[] = [];
    while (index < items.length) {
      const next = items[index];
      const nextTurn = turnIdOf(next);
      if (nextTurn !== turnId) {
        if (next.kind === "notification" && group.length > 0 && continuesTurn(items, index, turnId)) {
          group.push(next);
          index += 1;
          continue;
        }
        break;
      }
      group.push(next);
      index += 1;
    }
    const turn = turns.find((candidate) => candidate.id === turnId);
    const ended = turn?.status === "done" || turn?.status === "stopped";
    const hasWork = group.some((entry) => entry.kind === "reasoning" || entry.kind === "tool");
    const collapseWork = (options?.turnFoldMode ?? "compact") === "compact";
    const bodyEnd = bodyEndOf(group);
    const prominentIds = turn && ended && hasWork ? prominentToolIdsForTurn(group, options) : null;
    const workItems = turn && ended && hasWork && collapseWork
      ? group.filter((entry, entryIndex) => {
        const foldable = entry.kind === "reasoning" || entry.kind === "tool" || entry.kind === "markdown" || entry.kind === "notification";
        return entryIndex < bodyEnd && foldable && !prominentIds!.has(entry.id);
      })
      : [];
    const workItemSet = new Set(workItems);
    if (turn && ended && hasWork && collapseWork && workItems.length > 0) {
      rows.push({ id: `work-${turnId}`, type: "work", turn, items: workItems });
      if (isTurnExpanded(turnId)) pushGrouped(workItems, prominentIds ?? undefined);
    }
    pushGrouped(group.filter((entry) => !workItemSet.has(entry)), prominentIds ?? undefined);
    if (turn?.changes.length) rows.push({ id: `changes-${turnId}`, type: "changes", turn });
    if (turn && ended) {
      rows.push({
        id: `actions-${turnId}`,
        type: "actions",
        turn,
        markdown: group.filter((entry): entry is MarkdownItem => entry.kind === "markdown"),
      });
    }
  }
  return rows;
}

function sameConversationItem(previous: ChatItem, next: ChatItem): boolean {
  if (previous.kind !== next.kind || previous.id !== next.id) return false;
  if (previous.kind === "markdown" || previous.kind === "reasoning") {
    return next.kind === previous.kind &&
      previous.turnId === next.turnId &&
      previous.streaming === next.streaming &&
      previous.sources === next.sources;
  }
  return previous === next;
}

function sameConversationRow(previous: ConversationRow, next: ConversationRow): boolean {
  if (previous.id !== next.id || previous.type !== next.type) return false;
  if (previous.type === "item" && next.type === "item") return sameConversationItem(previous.item, next.item);
  if (previous.type === "activity" && next.type === "activity") {
    return previous.items.length === next.items.length &&
      previous.items.every((item, itemIndex) => sameConversationItem(item, next.items[itemIndex]));
  }
  if (previous.type === "work" && next.type === "work") {
    return previous.turn === next.turn && previous.items.length === next.items.length &&
      previous.items.every((item, itemIndex) => sameConversationItem(item, next.items[itemIndex]));
  }
  if (previous.type === "changes" && next.type === "changes") return previous.turn === next.turn;
  if (previous.type === "actions" && next.type === "actions") {
    return previous.turn === next.turn && previous.markdown.length === next.markdown.length &&
      previous.markdown.every((item, itemIndex) => sameConversationItem(item, next.markdown[itemIndex]));
  }
  return false;
}

export function conversationRowsEqual(previous: ConversationRow[], next: ConversationRow[]): boolean {
  return previous.length === next.length && previous.every((row, index) => sameConversationRow(row, next[index]));
}

export function turnDurationMs(turn: TurnState | undefined): number | undefined {
  const statsDuration = turn?.stats?.duration_ms;
  return statsDuration && statsDuration > 0 ? statsDuration : turn?.durationMs;
}

export function taskStatusLabel(status: JobStatus): string {
  switch (status) {
    case "queued": return t("tasks.status.queued");
    case "running": return t("tasks.status.running");
    case "completed": return t("tasks.status.completed");
    case "failed": return t("tasks.status.failed");
    case "timed_out": return t("tasks.status.timed_out");
    case "killed": return t("tasks.status.killed");
    case "lost": return t("tasks.status.lost");
  }
}

export function formatDuration(ms: number, prefix = ""): string {
  const seconds = Math.max(1, Math.round(ms / 1000));
  const value = seconds >= 60
    ? t("conversation.duration.minutes_seconds", { minutes: Math.floor(seconds / 60), seconds: seconds % 60 })
    : t("conversation.duration.seconds", { seconds });
  return `${prefix}${value}`;
}

export function formatCompactDuration(ms: number): string {
  const seconds = Math.max(0, ms) / 1000;
  return `${seconds.toFixed(1)}s`;
}

export function turnSpeed(stats: TurnUsageStats): number | null {
  const decodeMs = stats.api_ms - stats.ttft_ms;
  return stats.ttft_ms > 0 && decodeMs > 0 && stats.output > 0
    ? stats.output / (decodeMs / 1000)
    : null;
}

export function turnTimingBreakdown(stats: TurnUsageStats): { key: MessageKey; value: number }[] {
  const rows: { key: MessageKey; value: number }[] = [
    { key: "turn.model_time", value: stats.api_ms },
  ];
  const hasBreakdown = stats.user_wait_ms > 0 || stats.tool_exec_ms > 0 || stats.tool_wall_ms > 0 ||
    stats.compact_ms > 0 || stats.hook_ms > 0 || stats.review_ms > 0 || stats.overhead_ms > 0;
  if (!hasBreakdown) {
    if (stats.tool_ms > 0) rows.push({ key: "turn.tool_time", value: stats.tool_ms });
    return rows;
  }
  const optional: { key: MessageKey; value: number }[] = [
    { key: "turn.tool_exec", value: stats.tool_exec_ms },
    { key: "turn.tool_wall", value: stats.tool_wall_ms },
    { key: "turn.user_wait", value: stats.user_wait_ms },
    { key: "turn.review", value: stats.review_ms },
    { key: "turn.hook_time", value: stats.hook_ms },
    { key: "turn.compact", value: stats.compact_ms },
    { key: "turn.overhead", value: stats.overhead_ms },
  ];
  rows.push(...optional.filter((row) => row.value > 0));
  return rows;
}

export function formatTokens(value: number): string {
  if (value >= 1_000_000_000) return `${(value / 1_000_000_000).toFixed(1).replace(/\.0$/, "")}B`;
  if (value >= 1_000_000) return `${(value / 1_000_000).toFixed(1).replace(/\.0$/, "")}M`;
  if (value >= 1000) return `${(value / 1000).toFixed(1).replace(/\.0$/, "")}K`;
  return String(Math.round(value));
}

export function formatClock(ms: number, nowMs = Date.now()): string {
  if (!ms) return "";
  const date = new Date(ms);
  const now = new Date(nowMs);
  const pad = (value: number) => String(value).padStart(2, "0");
  const time = `${pad(date.getHours())}:${pad(date.getMinutes())}`;
  return date.toDateString() === now.toDateString()
    ? time
    : `${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${time}`;
}

export type OrbVariant =
  | "working"
  | "searching"
  | "solving"
  | "listening"
  | "connecting"
  | "weaving"
  | "composing"
  | "breathing"
  | "shaping";

export type OrbPreference = "auto" | OrbVariant | "classic";

export type BorderBeamPreference = "off" | "ocean" | "colorful" | "sunset" | "mono";

export const ORB_PREFERENCE_OPTIONS: readonly OrbPreference[] = [
  "auto",
  "solving",
  "searching",
  "working",
  "composing",
  "weaving",
  "connecting",
  "breathing",
  "listening",
  "shaping",
  "classic",
];

export const BORDER_BEAM_OPTIONS: readonly BorderBeamPreference[] = [
  "off",
  "ocean",
  "colorful",
  "sunset",
  "mono",
];

export function isOrbPreference(value: unknown): value is OrbPreference {
  return typeof value === "string" && (ORB_PREFERENCE_OPTIONS as readonly string[]).includes(value);
}

export function isBorderBeamPreference(value: unknown): value is BorderBeamPreference {
  return typeof value === "string" && (BORDER_BEAM_OPTIONS as readonly string[]).includes(value);
}

export function resolveOrbVariant(
  preference: OrbPreference,
  semantic: OrbVariant,
): OrbVariant | null {
  if (preference === "classic") return null;
  if (preference === "auto") return semantic;
  return preference;
}

export function orbVariantForTool(tool: string): OrbVariant {
  switch (tool) {
    case "Read":
    case "Glob":
    case "Grep":
    case "WebSearch":
    case "FetchURL":
    case "MemorySearch":
    case "ToolSearch":
    case "TaskList":
    case "RoutineList":
      return "searching";
    case "Write":
    case "Edit":
    case "ApplyPatch":
    case "MemoryUpdate":
    case "TaskCreate":
    case "TaskUpdate":
    case "TaskComment":
    case "RoutineCreate":
    case "RoutineUpdate":
      return "composing";
    case "Agent":
    case "AgentSwarm":
      return "weaving";
    case "Browser":
    case "Desktop":
      return "connecting";
    case "TodoList":
    case "ExitPlanMode":
      return "solving";
    default:
      return "working";
  }
}

export function orbVariantForActiveTurn(items: ChatItem[]): OrbVariant {
  for (let i = items.length - 1; i >= 0; i -= 1) {
    const entry = items[i];
    if (entry.kind === "tool" && (entry.status === "input" || entry.status === "running")) {
      return orbVariantForTool(effectiveToolName(entry));
    }
    if (entry.kind === "reasoning" && entry.streaming) {
      return "solving";
    }
    if (entry.kind === "markdown" && entry.streaming) {
      return "composing";
    }
  }
  return "working";
}

export function isExecTool(tool: string): boolean {
  return tool === "ExecCommand" || tool === "Bash" || tool === "Shell";
}

export function toolIcon(tool: string): IconName {
  if (isExecTool(tool) || tool === "WriteStdin") return "square-terminal";
  switch (tool) {
    case "Read": return "eye";
    case "Write": return "file-plus";
    case "Edit":
    case "ApplyPatch": return "file-pen";
    case "Glob": return "folder-search";
    case "Grep": return "text-search";
    case "Lsp": return "code";
    case "TodoList": return "list-todo";
    case "FetchURL": return "globe";
    case "Browser": return "globe";
    case "Desktop": return "monitor";
    case "RunCode": return "code";
    case "Worktree": return "git-branch";
    case "AskUserQuestion": return "message-circle-question-mark";
    case "MemoryUpdate": return "book-marked";
    case "MemorySearch": return "book-search";
    case "SessionSearch":
    case "ControlPlaneSessionSearch": return "text-search";
    case "SessionRead": return "message-square";
    case "TaskList": return "list-checks";
    case "TaskCreate": return "list-todo";
    case "TaskUpdate": return "list-checks";
    case "TaskComment": return "message-square";
    case "RoutineList":
    case "RoutineCreate":
    case "RoutineUpdate":
    case "RoutineDelete":
    case "RoutineFinish": return "clock";
    case "Agent":
    case "AgentSwarm": return "bot";
    default: return "settings";
  }
}

export function toolLabel(tool: string, running: boolean): string {
  if (isExecTool(tool)) return running ? t("tools.running") : t("tools.terminal");
  switch (tool) {
    case "WriteStdin": return running ? t("tools.writing_stdin") : t("tools.write_stdin");
    case "Read": return t("tools.read");
    case "Write": return running ? t("tools.writing") : t("tools.write");
    case "Edit": return running ? t("tools.editing") : t("tools.edit");
    case "ApplyPatch": return running ? t("tools.patching") : t("tools.patch");
    case "Glob": return t("tools.glob");
    case "Grep": return t("tools.grep");
    case "Lsp": return t("tools.lsp");
    case "TodoList": return t("tools.todo");
    case "FetchURL": return t("tools.fetch_url");
    case "Browser": return t("tools.browser");
    case "Desktop": return t("tools.desktop");
    case "RunCode": return running ? t("tools.running_code") : t("tools.run_code");
    case "Worktree": return t("tools.worktree");
    case "JobWait": return t("tools.wait_for");
    case "JobList":
    case "JobOutput":
    case "JobStop": return t("tools.background_job");
    case "AskUserQuestion": return t("tools.ask_user");
    case "ExitPlanMode": return t("tools.exit_plan");
    case "MemoryUpdate": return running ? t("tools.memory_updating") : t("tools.memory_update");
    case "MemorySearch": return running ? t("tools.memory_searching") : t("tools.memory_search");
    case "SessionSearch":
    case "ControlPlaneSessionSearch": return running ? t("tools.session_searching") : t("tools.session_search");
    case "SessionRead": return t("tools.session_read");
    case "TaskList": return running ? t("tools.task_listing") : t("tools.task_list");
    case "TaskCreate": return running ? t("tools.task_creating") : t("tools.task_create");
    case "TaskUpdate": return running ? t("tools.task_updating") : t("tools.task_update");
    case "TaskComment": return running ? t("tools.task_commenting") : t("tools.task_comment");
    case "RoutineList": return running ? t("tools.routine_listing") : t("tools.routine_list");
    case "RoutineCreate": return running ? t("tools.routine_creating") : t("tools.routine_create");
    case "RoutineUpdate": return running ? t("tools.routine_updating") : t("tools.routine_update");
    case "RoutineDelete": return running ? t("tools.routine_deleting") : t("tools.routine_delete");
    case "RoutineFinish": return t("tools.routine_finish");
    default: return tool;
  }
}

export function readLineCount(output: string): number {
  return output.split("\n").filter((line) => /^\d+\t/.test(line)).length;
}

export function readFirstLine(output: string): number | undefined {
  const match = /^(\d+)\t/.exec(output.split("\n")[0] ?? "");
  return match ? Number(match[1]) : undefined;
}

export type ReadCode = { lines: { number: number; text: string }[]; notes: string[] };

export function parseReadOutput(output: string): ReadCode | null {
  const lines: ReadCode["lines"] = [];
  const notes: string[] = [];
  for (const line of output.split("\n")) {
    const match = /^(\d+)\t([\s\S]*)$/.exec(line);
    if (match) lines.push({ number: Number(match[1]), text: match[2] });
    else if (line.trim()) notes.push(line);
  }
  return lines.length ? { lines, notes } : null;
}

export type SearchResult = { path: string; line?: number; content?: string };

export function parseSearchOutput(tool: string, output: string): { rows: SearchResult[]; notes: string[] } | null {
  const rows: SearchResult[] = [];
  const notes: string[] = [];
  const source = tool === "Glob" ? output.split("\n\n")[0] : output;
  for (const line of source.split("\n")) {
    if (!line.trim() || line === "--") continue;
    if ((line.startsWith("[") && line.endsWith("]")) || line.startsWith("(")) {
      notes.push(line);
      continue;
    }
    if (tool === "Grep") {
      const match = /^(.*?):(\d+): ([\s\S]*)$/.exec(line);
      if (match) {
        rows.push({ path: match[1], line: Number(match[2]), content: match[3] });
        continue;
      }
      const count = /^(.*):(\d+)$/.exec(line);
      if (count) {
        rows.push({ path: count[1], content: count[2] });
        continue;
      }
    }
    rows.push({ path: line });
  }
  return rows.length ? { rows, notes } : null;
}

export type MemoryUpdateInfo = {
  scope?: "bot" | "workspace" | "shared";
  action?: string;
  file?: string;
  touchedFiles: string[];
  text?: string;
  oldText?: string;
  until?: string;
  removedCount: number;
  redactedCount: number;
  archivedEntries: number;
  budget?: {
    lines: number;
    max_lines: number;
    bytes: number;
    max_bytes: number;
    over_budget?: boolean;
  };
};

export function parseMemoryUpdate(detail: string, output: string): MemoryUpdateInfo | null {
  let req: Record<string, unknown> | null = null;
  let res: Record<string, unknown> | null = null;
  try {
    if (detail.trim()) req = JSON.parse(detail) as Record<string, unknown>;
  } catch {
    req = null;
  }
  try {
    if (output.trim()) res = JSON.parse(output) as Record<string, unknown>;
  } catch {
    res = null;
  }
  if (!req && !res) return null;
  const rawScope = (res?.scope ?? req?.scope) as string | undefined;
  const scope = rawScope === "bot" || rawScope === "workspace" || rawScope === "shared"
    ? rawScope
    : undefined;
  const action = typeof res?.action === "string"
    ? res.action
    : typeof req?.action === "string"
      ? req.action
      : undefined;
  const file = typeof res?.file === "string"
    ? res.file
    : typeof req?.topic === "string" && req.topic.trim()
      ? (req.topic.trim().endsWith(".md") ? req.topic.trim() : `${req.topic.trim()}.md`)
      : "MEMORY.md";
  const touchedFiles = Array.isArray(res?.touched_files)
    ? res.touched_files.filter((entry): entry is string => typeof entry === "string")
    : [];
  const budgetRaw = res?.budget as Record<string, unknown> | undefined;
  const budget = budgetRaw && typeof budgetRaw.lines === "number" && typeof budgetRaw.max_lines === "number"
    ? {
        lines: budgetRaw.lines,
        max_lines: budgetRaw.max_lines,
        bytes: typeof budgetRaw.bytes === "number" ? budgetRaw.bytes : 0,
        max_bytes: typeof budgetRaw.max_bytes === "number" ? budgetRaw.max_bytes : 0,
        over_budget: Boolean(budgetRaw.over_budget),
      }
    : undefined;
  return {
    scope,
    action,
    file,
    touchedFiles,
    text: typeof req?.text === "string" ? req.text : undefined,
    oldText: typeof req?.old_text === "string" ? req.old_text : undefined,
    until: typeof req?.until === "string" ? req.until : undefined,
    removedCount: typeof res?.removed_count === "number" ? res.removed_count : 0,
    redactedCount: typeof res?.redacted_count === "number" ? res.redacted_count : 0,
    archivedEntries: typeof res?.archived_entries === "number" ? res.archived_entries : 0,
    budget,
  };
}

export type MemorySearchInfo = {
  scope?: "all" | "bot" | "workspace" | "shared";
  query?: string;
  file?: string;
  hitCount: number;
  fileCount: number;
  snippets: Array<{ scope?: string; file: string; preview: string }>;
};

export function parseMemorySearch(detail: string, output: string): MemorySearchInfo | null {
  let req: Record<string, unknown> | null = null;
  let res: Record<string, unknown> | null = null;
  try {
    if (detail.trim()) req = JSON.parse(detail) as Record<string, unknown>;
  } catch {
    req = null;
  }
  try {
    if (output.trim()) res = JSON.parse(output) as Record<string, unknown>;
  } catch {
    res = null;
  }
  if (!req && !res) return null;
  const rawScope = req?.scope;
  const scope = rawScope === "all" || rawScope === "bot" || rawScope === "workspace" || rawScope === "shared"
    ? rawScope
    : undefined;
  const snippets: Array<{ scope?: string; file: string; preview: string }> = [];
  let hitCount = 0;
  let fileCount = 0;
  const rawMatches = Array.isArray(res?.matches)
    ? (res.matches as Array<Record<string, unknown>>)
    : Array.isArray(res?.hits)
      ? (res.hits as Array<Record<string, unknown>>)
      : null;
  if (rawMatches) {
    hitCount = rawMatches.length;
    for (const entry of rawMatches) {
      if (typeof entry?.file === "string") {
        snippets.push({
          scope: typeof entry.scope === "string" ? entry.scope : undefined,
          file: entry.file,
          preview: typeof entry.snippet === "string"
            ? entry.snippet
            : typeof entry.passage === "string"
              ? entry.passage
              : typeof entry.text === "string"
                ? entry.text
                : "",
        });
      }
    }
  } else if (Array.isArray(res?.files)) {
    fileCount = res.files.length;
    for (const entry of res.files as Array<Record<string, unknown>>) {
      if (typeof entry?.file === "string") {
        snippets.push({
          scope: typeof entry.scope === "string" ? entry.scope : undefined,
          file: entry.file,
          preview: typeof entry.content === "string" ? entry.content.slice(0, 240) : "",
        });
      }
    }
  } else if (Array.isArray(res?.scopes)) {
    for (const sc of res.scopes as Array<Record<string, unknown>>) {
      const scopeName = typeof sc?.scope === "string" ? sc.scope : undefined;
      const files = Array.isArray(sc?.files) ? (sc.files as Array<Record<string, unknown>>) : [];
      fileCount += files.length;
      for (const entry of files) {
        if (typeof entry?.file === "string") {
          snippets.push({
            scope: scopeName,
            file: entry.file,
            preview: typeof entry.preview === "string" ? entry.preview : "",
          });
        }
      }
    }
  }
  return {
    scope,
    query: typeof req?.query === "string" ? req.query : undefined,
    file: typeof req?.file === "string" ? req.file : undefined,
    hitCount,
    fileCount,
    snippets,
  };
}

export function isTaskTool(tool: string): boolean {
  return tool === "TaskList"
    || tool === "TaskCreate"
    || tool === "TaskUpdate"
    || tool === "TaskComment";
}

export type TeamTaskToolEntry = {
  taskId: string;
  number: number;
  title: string;
  status: string;
  assignee?: string;
  resultSummary?: string;
  ready?: boolean;
  waitingOn: string[];
};

export type TaskToolInfo = {
  action: "list" | "create" | "update";
  channelId?: string;
  task?: TeamTaskToolEntry;
  tasks: TeamTaskToolEntry[];
  unlocked: Array<{ taskId: string; number: number; title: string; assignee?: string }>;
};

function parseTaskEntry(raw: Record<string, unknown> | undefined): TeamTaskToolEntry | undefined {
  if (!raw || typeof raw !== "object") return undefined;
  const title = typeof raw.title === "string" ? raw.title : "";
  const taskId = typeof raw.task_id === "string" ? raw.task_id : "";
  const number = typeof raw.number === "number" ? raw.number : 0;
  if (!title && !taskId && number <= 0) return undefined;
  const waitingOn = Array.isArray(raw.waiting_on)
    ? raw.waiting_on.filter((v): v is string => typeof v === "string")
    : [];
  return {
    taskId,
    number,
    title,
    status: typeof raw.status === "string" ? raw.status : "todo",
    assignee: typeof raw.assignee_bot_id === "string" && raw.assignee_bot_id.trim()
      ? raw.assignee_bot_id.trim()
      : undefined,
    resultSummary: typeof raw.result_summary === "string" && raw.result_summary.trim()
      ? raw.result_summary.trim()
      : undefined,
    ready: typeof raw.ready === "boolean" ? raw.ready : undefined,
    waitingOn,
  };
}

export function parseTaskTool(tool: string, detail: string, output: string): TaskToolInfo | null {
  let req: Record<string, unknown> | null = null;
  let res: Record<string, unknown> | null = null;
  try {
    if (detail.trim()) req = JSON.parse(detail) as Record<string, unknown>;
  } catch {
    req = null;
  }
  try {
    if (output.trim()) res = JSON.parse(output) as Record<string, unknown>;
  } catch {
    res = null;
  }
  if (!req && !res) return null;
  const action: TaskToolInfo["action"] = tool === "TaskCreate"
    ? "create"
    : tool === "TaskUpdate"
      ? "update"
      : "list";
  const channelId = typeof res?.channel_id === "string" ? res.channel_id : undefined;
  let task = parseTaskEntry(res?.task as Record<string, unknown> | undefined);
  if (!task && req && (action === "create" || action === "update")) {
    const ref = typeof req.task === "string" ? req.task : "";
    const parsedNum = /^#?(\d+)$/.exec(ref.trim());
    task = {
      taskId: parsedNum ? "" : ref,
      number: parsedNum ? Number(parsedNum[1]) : 0,
      title: typeof req.title === "string" ? req.title : ref,
      status: typeof req.status === "string" ? req.status : (action === "create" ? "todo" : ""),
      assignee: typeof req.assignee_bot_id === "string" && req.assignee_bot_id.trim()
        ? req.assignee_bot_id.trim()
        : undefined,
      resultSummary: typeof req.result_summary === "string" && req.result_summary.trim()
        ? req.result_summary.trim()
        : undefined,
      waitingOn: [],
    };
  }
  const tasks = Array.isArray(res?.tasks)
    ? (res.tasks as Array<Record<string, unknown>>)
      .map((entry) => parseTaskEntry(entry))
      .filter((entry): entry is TeamTaskToolEntry => Boolean(entry))
    : [];
  const unlocked = Array.isArray(res?.unlocked_tasks)
    ? (res.unlocked_tasks as Array<Record<string, unknown>>)
      .map((entry) => ({
        taskId: typeof entry.task_id === "string" ? entry.task_id : "",
        number: typeof entry.number === "number" ? entry.number : 0,
        title: typeof entry.title === "string" ? entry.title : "",
        assignee: typeof entry.assignee_bot_id === "string" && entry.assignee_bot_id.trim()
          ? entry.assignee_bot_id.trim()
          : undefined,
      }))
      .filter((entry) => Boolean(entry.title || entry.taskId || entry.number > 0))
    : [];
  return {
    action,
    channelId,
    task,
    tasks,
    unlocked,
  };
}

export function pathParts(path: string): { directory: string; name: string } {
  const normalized = path.replace(/[\\/]+$/, "");
  const index = Math.max(normalized.lastIndexOf("/"), normalized.lastIndexOf("\\"));
  return index < 0
    ? { directory: "", name: normalized }
    : { directory: normalized.slice(0, index + 1), name: normalized.slice(index + 1) };
}

export function changeTotals(changes: EditDiff[]): { additions: number; deletions: number } {
  return changes.reduce((totals, change) => ({
    additions: totals.additions + change.additions,
    deletions: totals.deletions + change.deletions,
  }), { additions: 0, deletions: 0 });
}

export function userMessageIsLong(text: string): boolean {
  return text.split("\n").length > 5 || text.length > 320;
}

export function resolveActiveUserRow(
  userRows: readonly number[],
  visibleRows: readonly number[],
  atLatest: boolean,
): number | null {
  if (userRows.length === 0) return null;
  if (atLatest) return userRows.length - 1;
  const visible = [...new Set(visibleRows)].sort((a, b) => a - b);
  if (visible.length === 0) return null;
  for (const row of visible) {
    const index = userRows.indexOf(row);
    if (index >= 0) return index;
  }
  const owner = userRows.findLastIndex((row) => row <= visible[0]);
  return owner >= 0 ? owner : 0;
}

export type MentionSegment = { type: "text" | "file" | "image" | "skill"; text: string; index?: number };

export function mentionSegments(
  text: string,
  files: string[],
  imageCount: number,
  skills: readonly string[] = [],
): MentionSegment[] {
  const pattern = /(?:^|(?<=\s))\/([^\s]+)|(@[^\s]+|Image \d+)/g;
  const segments: MentionSegment[] = [];
  let last = 0;
  for (const match of text.matchAll(pattern)) {
    const index = match.index ?? 0;
    if (index > last) segments.push({ type: "text", text: text.slice(last, index) });
    const value = match[0];
    if (match[1] && skills.includes(match[1])) {
      segments.push({ type: "skill", text: match[1] });
    } else if (value.startsWith("@") && files.includes(value.slice(1))) {
      segments.push({ type: "file", text: value.slice(1) });
    } else {
      const image = /^Image (\d+)$/.exec(value);
      const number = image ? Number(image[1]) : 0;
      if (number > 0 && number <= imageCount) segments.push({ type: "image", text: value, index: number - 1 });
      else segments.push({ type: "text", text: value });
    }
    last = index + value.length;
  }
  if (last < text.length) segments.push({ type: "text", text: text.slice(last) });
  return segments.length ? segments : [{ type: "text", text }];
}

export function lastNonEmptyLine(text: string): string {
  let end = text.length;
  while (end > 0) {
    const nl = text.lastIndexOf("\n", end - 1);
    const line = text.slice(nl + 1, end).trim();
    if (line) return line;
    end = nl;
  }
  return "";
}

function locateJsonStringStart(text: string, key: string): number {
  const marker = `"${key}"`;
  const keyIndex = text.indexOf(marker);
  if (keyIndex < 0) return -1;
  const colon = text.indexOf(":", keyIndex + marker.length);
  if (colon < 0) return -1;
  let index = colon + 1;
  while (index < text.length) {
    const code = text.charCodeAt(index);
    if (code === 32 || code === 10 || code === 13 || code === 9) {
      index += 1;
    } else {
      break;
    }
  }
  return index < text.length && text.charCodeAt(index) === 34 ? index + 1 : -1;
}

const SIMPLE_JSON_ESCAPES: Record<number, string> = {
  110: "\n", // n
  114: "\r", // r
  116: "\t", // t
  98: "\b",  // b
  102: "\f", // f
};

export function partialJsonField(text: string, key: string): string {
  const start = locateJsonStringStart(text, key);
  if (start < 0) return "";
  let index = start;
  let chunkStart = start;
  let parts: string[] | null = null;
  const len = text.length;
  while (index < len) {
    const code = text.charCodeAt(index);
    if (code === 34) {
      // '"'
      if (!parts) return text.slice(chunkStart, index);
      if (index > chunkStart) parts.push(text.slice(chunkStart, index));
      return parts.join("");
    }
    if (code !== 92) {
      // not '\\'
      index += 1;
      continue;
    }
    if (!parts) parts = [];
    if (index > chunkStart) parts.push(text.slice(chunkStart, index));
    index += 1;
    if (index >= len) {
      chunkStart = len;
      break;
    }
    const escaped = text.charCodeAt(index);
    const simple = SIMPLE_JSON_ESCAPES[escaped];
    if (simple !== undefined) {
      parts.push(simple);
      index += 1;
      chunkStart = index;
      continue;
    }
    if (escaped === 117) {
      // 'u'
      if (index + 5 > len) {
        chunkStart = len;
        break;
      }
      const hex = text.slice(index + 1, index + 5);
      if (!/^[0-9a-fA-F]{4}$/.test(hex)) {
        chunkStart = len;
        break;
      }
      parts.push(String.fromCharCode(Number.parseInt(hex, 16)));
      index += 5;
      chunkStart = index;
      continue;
    }
    parts.push(text[index]);
    index += 1;
    chunkStart = index;
  }
  if (!parts) return text.slice(chunkStart);
  if (chunkStart < len) parts.push(text.slice(chunkStart));
  return parts.join("");
}

/**
 * Counts decoded lines in a partial JSON string field without allocating the
 * decoded string or an array of lines (matches `partialJsonField().split("\n").length`,
 * returning 0 when the field is absent or empty).
 */
export function partialJsonFieldLineCount(text: string, key: string): number {
  let index = locateJsonStringStart(text, key);
  if (index < 0) return 0;
  const len = text.length;
  let hasContent = false;
  let newlines = 0;
  while (index < len) {
    const code = text.charCodeAt(index);
    if (code === 34) {
      // '"'
      break;
    }
    if (code !== 92) {
      hasContent = true;
      if (code === 10) newlines += 1;
      index += 1;
      continue;
    }
    index += 1;
    if (index >= len) break;
    const escaped = text.charCodeAt(index);
    if (escaped === 110) {
      // '\n'
      hasContent = true;
      newlines += 1;
      index += 1;
      continue;
    }
    if (escaped === 117) {
      // '\uXXXX'
      if (index + 5 > len) break;
      const hex = text.slice(index + 1, index + 5);
      if (!/^[0-9a-fA-F]{4}$/.test(hex)) break;
      hasContent = true;
      if (Number.parseInt(hex, 16) === 10) newlines += 1;
      index += 5;
      continue;
    }
    hasContent = true;
    index += 1;
  }
  return hasContent ? newlines + 1 : 0;
}

export type StreamingDiffRow = { kind: "added" | "deleted"; text: string };
export type StreamingDiffCounts = { additions: number; deletions: number };

export function streamingDiffCounts(tool: string, detail: string): StreamingDiffCounts {
  if (tool === "Write") {
    return { additions: partialJsonFieldLineCount(detail, "content"), deletions: 0 };
  }
  if (tool === "Edit") {
    return {
      additions: partialJsonFieldLineCount(detail, "new_string"),
      deletions: partialJsonFieldLineCount(detail, "old_string"),
    };
  }
  return { additions: 0, deletions: 0 };
}

export function streamingDiffRows(tool: string, detail: string): StreamingDiffRow[] {
  const lines = (value: string, kind: StreamingDiffRow["kind"]) => value
    ? value.split("\n").map((text) => ({ kind, text }))
    : [];
  if (tool === "Write") {
    return lines(partialJsonField(detail, "content"), "added");
  }
  if (tool === "Edit") {
    return [
      ...lines(partialJsonField(detail, "old_string"), "deleted"),
      ...lines(partialJsonField(detail, "new_string"), "added"),
    ];
  }
  return [];
}

/**
 * Extract a clean single-line header preview while a tool call's JSON
 * arguments are still streaming (`status === "input"`). Returns `""` when the
 * leading display key (`path`, `description`, `command`) has not arrived yet,
 * so raw JSON fragments like `{"new_string":"...` never leak into the header.
 */
export function streamingToolInputPreview(tool: string, detail: string): string {
  if (!detail) return "";
  if (tool === "Write" || tool === "Edit" || tool === "Read" || tool === "ApplyPatch") {
    return partialJsonField(detail, "path").split(/\s+/).join(" ");
  }
  if (tool === "RunCode") {
    return partialJsonField(detail, "description").split(/\s+/).join(" ");
  }
  if (tool === "Bash" || tool === "ExecCommand") {
    return partialJsonField(detail, "command").split(/\s+/).join(" ");
  }
  const trimmed = detail.trimStart();
  if (trimmed.startsWith("{") || trimmed.startsWith("[")) return "";
  const preview = detail.length > 256 ? detail.slice(0, 256) : detail;
  return preview.split(/\s+/).join(" ");
}

export type TaskMessageKind = "dispatch" | "comment";

export interface ParsedTaskMessageEnvelope {
  kind: TaskMessageKind;
  taskId: string;
  ref: string;
  title: string;
  content: string;
  context: string;
}

function escapeXmlAttr(value: string): string {
  return value
    .replace(/&/g, "&amp;")
    .replace(/"/g, "&quot;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/\r?\n/g, " ");
}

function unescapeXmlAttr(value: string): string {
  return value
    .replace(/&quot;/g, "\"")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&amp;/g, "&");
}

/**
 * Wrap a task dispatch or task comment sent to an execution session in a lightweight
 * XML envelope matching Pig Code's `<notification>` convention: models receive the full
 * `<task-context>` instructions while `UserRow` renders a clean source header + `<content>`.
 */
export function formatTaskMessageEnvelope(input: {
  kind: TaskMessageKind;
  taskId: string;
  ref: string;
  title: string;
  content: string;
  context?: string;
}): string {
  const openTag = `<task-message kind="${escapeXmlAttr(input.kind)}" task_id="${escapeXmlAttr(input.taskId)}" ref="${escapeXmlAttr(input.ref)}" title="${escapeXmlAttr(input.title)}">`;
  const parts = [
    openTag,
    `<content>\n${input.content.trim()}\n</content>`,
  ];
  const ctx = input.context?.trim();
  if (ctx) {
    parts.push(`<task-context>\n${ctx}\n</task-context>`);
  }
  parts.push("</task-message>");
  return parts.join("\n");
}

/**
 * Parse a `<task-message ...>` envelope produced by `formatTaskMessageEnvelope`.
 * Returns `null` for normal user chat messages.
 */
export function parseTaskMessageEnvelope(raw: string): ParsedTaskMessageEnvelope | null {
  const trimmed = raw.trim();
  if (!trimmed.startsWith("<task-message ") || !trimmed.endsWith("</task-message>")) {
    return null;
  }
  const openEnd = trimmed.indexOf(">");
  if (openEnd < 0) return null;
  const header = trimmed.slice("<task-message ".length, openEnd);
  const attrs: Record<string, string> = {};
  const attrRe = /([a-z_]+)="([^"]*)"/g;
  let match: RegExpExecArray | null;
  while ((match = attrRe.exec(header)) !== null) {
    attrs[match[1]!] = unescapeXmlAttr(match[2]!);
  }
  const taskId = attrs.task_id?.trim() ?? "";
  if (!taskId) return null;
  const kind: TaskMessageKind = attrs.kind === "dispatch" ? "dispatch" : "comment";
  const ref = attrs.ref?.trim() || `#?`;
  const title = attrs.title?.trim() || taskId;
  const inner = trimmed.slice(openEnd + 1, trimmed.length - "</task-message>".length);
  const contentMatch = /<content>\r?\n?([\s\S]*?)\r?\n?<\/content>/.exec(inner);
  if (!contentMatch) return null;
  const contextMatch = /<task-context>\r?\n?([\s\S]*?)\r?\n?<\/task-context>/.exec(inner);
  return {
    kind,
    taskId,
    ref,
    title,
    content: contentMatch[1]!.trim(),
    context: contextMatch ? contextMatch[1]!.trim() : "",
  };
}

export interface UiActionField {
  readonly key: string;
  readonly value: string;
}

export interface ParsedUiActionEnvelope {
  readonly action: string;
  readonly ui: string;
  readonly context: Record<string, unknown>;
  readonly fields: UiActionField[];
  readonly rawJson: string;
}

function formatUiActionValue(value: unknown): string {
  if (value === null || value === undefined) return "";
  if (typeof value === "string") return value.trim();
  if (typeof value === "number" || typeof value === "boolean") return String(value);
  try {
    const compact = JSON.stringify(value);
    return compact.length > 120 ? `${compact.slice(0, 119)}…` : compact;
  } catch {
    return String(value);
  }
}

/**
 * Parses an A2UI action reply sent back by an interactive UI extension:
 *
 * ```text
 * [A2UI Action: demo_submit]
 * ```json
 * { "ui": "...", "action": "demo_submit", "context": { ... } }
 * ```
 * ```
 */
export function parseUiActionEnvelope(raw: string): ParsedUiActionEnvelope | null {
  const trimmed = raw.trim();
  const match = /^\[A2UI Action:\s*([^\]]+)\]\s*\r?\n```(?:json)?\s*\r?\n([\s\S]*?)\r?\n```$/i.exec(trimmed);
  if (!match) return null;
  const headerAction = match[1]!.trim();
  const jsonText = match[2]!.trim();
  if (!jsonText.startsWith("{")) return null;
  try {
    const parsed = JSON.parse(jsonText) as Record<string, unknown>;
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return null;
    const action = typeof parsed.action === "string" && parsed.action.trim()
      ? parsed.action.trim()
      : headerAction;
    const ui = typeof parsed.ui === "string" ? parsed.ui.trim() : "";
    const context = parsed.context && typeof parsed.context === "object" && !Array.isArray(parsed.context)
      ? (parsed.context as Record<string, unknown>)
      : {};
    const fields: UiActionField[] = Object.entries(context).map(([key, value]) => ({
      key,
      value: formatUiActionValue(value),
    }));
    return {
      action,
      ui,
      context,
      fields,
      rawJson: jsonText,
    };
  } catch {
    return null;
  }
}
